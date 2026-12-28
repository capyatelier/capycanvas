use super::*;
use crate::layer_tests::placement::{
    mask_snapshot, occurrence_mut, paint_document, paint_mut, reveal_all, set_mask, target,
};
use super::binning::{TipMetrics, bin_dabs, dab_moving_grain_xform, moving_grain_lod};
use crate::test_support::{canonical_pixels, complete, packet, submit_ready, submit_settled};
use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::{
    AssetId, BlendSpace, BrushAccumulation, BrushBlendMode, BrushGrain, BrushRendering, BrushTip,
    DefaultBrushPreset, Document, GrainBlendMode, GrainPlacement, Point, Rect, Selection, StrokeId,
    StrokeTool, default_brush,
};
use layer_render::{
    BrushStampRequest, CanvasRenderer, Dab, DabBatch, DabBatchKind, DabMode, DabStyle, FramePacket,
    HostImage, PixelFormat,
};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn step_strokes(engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, ts: &mut u64) {
    engine.backend_mut().poll_startup().unwrap();
    engine.backend_mut().wait_idle().unwrap();
    engine.render_frame_at(*ts).unwrap();
    let _ = engine.poll_stamp_publication().unwrap();
    engine.backend_mut().wait_idle().unwrap();
    *ts += 16_000_000;
}

fn step_until(engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, ts: &mut u64, done: impl Fn(&layer_engine::CanvasEngine<WgpuRasterizer>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        step_strokes(engine, ts);
        if done(engine) { return; }
        assert!(Instant::now() < deadline, "the canvas is still working after two minutes");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn settle_strokes(engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>, ts: &mut u64) {
    step_until(engine, ts, |engine| engine.backend().artwork_frame.is_some()
        && !engine.has_active_stroke()
        && !engine.has_pending_input()
        && !engine.has_pending_document_edits()
        && !engine.raster_backing_pending()
        && !engine.backend().has_pending_submission()
        && !engine.backend().stamp.merge_pending());
}

fn stamp_brush(preset: DefaultBrushPreset) -> layer_core::BrushSnapshot {
    layer_core::stamp_baseline(preset).unwrap_or_else(|| default_brush(preset))
}

trait SlotPoolTestExt {
    fn max_slots(&self) -> u32;
    fn set_max_slots(&mut self, max_slots: u32);
    fn active_slots(&self) -> u32;
    fn storage_bytes(&self) -> u64;
}

impl SlotPoolTestExt for SlotPool {
    fn max_slots(&self) -> u32 {
        self.max_slots
    }
    fn set_max_slots(&mut self, max_slots: u32) {
        self.max_slots = max_slots;
    }
    fn active_slots(&self) -> u32 {
        let retired: u32 = self.retired.iter().map(|(_, s, _)| s.len() as u32).sum();
        self.next_fresh.saturating_sub(self.free.len() as u32 + retired)
    }
    fn storage_bytes(&self) -> u64 {
        self.buffer._charge.bytes()
    }
}

impl SlotPoolTestExt for BlockPool {
    fn max_slots(&self) -> u32 {
        self.block_max_slots()
    }
    fn set_max_slots(&mut self, max_slots: u32) {
        self.set_block_max_slots(max_slots);
    }
    fn active_slots(&self) -> u32 {
        BlockPool::active_slots(self)
    }
    fn storage_bytes(&self) -> u64 {
        BlockPool::storage_bytes(self)
    }
}

trait StampTestExt {
    fn storage_bytes(&self) -> u64;
    fn active_slots(&self) -> u32;
    fn active_storage_mode(&self) -> Option<(StorageMode, Option<u32>)>;
    fn active_preview_storage_mode(&self) -> Option<(StorageMode, Option<u32>)>;
    fn active_display_preview_shift(&self) -> u32;
    fn reclaim_completed(&mut self);
}

impl StampTestExt for StampEngine {
    fn storage_bytes(&self) -> u64 {
        self.pools.iter().flatten().map(SlotPoolTestExt::storage_bytes).sum()
    }
    fn active_slots(&self) -> u32 {
        self.pools.iter().flatten().map(SlotPoolTestExt::active_slots).sum()
    }
    fn active_storage_mode(&self) -> Option<(StorageMode, Option<u32>)> {
        let active = self.active.as_ref()?;
        Some((active.storage, active.reduced.as_ref().map(|c| c.pitch)))
    }
    fn active_preview_storage_mode(&self) -> Option<(StorageMode, Option<u32>)> {
        self.active_storage_mode()
    }
    fn active_display_preview_shift(&self) -> u32 {
        self.active.as_ref().map_or(0, |a| a.display_preview_shift)
    }
    fn reclaim_completed(&mut self) {
        if self.merge_checkpoint.as_ref().is_some_and(|mcp| mcp.submission.submitted())
            && let Some(mut mcp) = self.merge_checkpoint.take()
                && let Some(committed) = mcp.committed.take()
            {
                self.retire_stroke(committed.merging.stroke, Some(mcp.submission));
            }
        self.reconcile_pools();
        for pool in self.pools.iter_mut().flatten() {
            pool.reclaim_completed();
        }
        for pool in self.preview_pools.iter_mut().flatten() {
            pool.reclaim_completed();
        }
        self.reclaim_idle_preview_pools();
    }
}

fn navigator_snapshot_pixels(r: &WgpuRasterizer) -> Option<(crate::display_mips::Plan, Vec<[f32; 4]>)> {
    let cache = r.navigator.cache()?;
    let committed = cache.pixels.committed_root()?;
    Some((cache.plan, crate::test_support::float_pixels(r, committed.view().texture())))
}

pub(super) fn make_dab(center: [f32; 2], radius: f32, color: [f32; 4], flow: f32, hardness: f32) -> Dab {
    Dab {
        center: Point { x: center[0], y: center[1] },
        radii: [radius, radius],
        rotation: [1.0, 0.0],
        dilution: 0.0, motion: [1.0, 0.0],
        color_rgba_linear: color,
        flow,
        hardness,
        texture_sign: [1.0, 1.0],
        material: [0.0, 0.0, 1.0, 0.0],
        previous: [0.0; 4],
        contact: [0.0; 4],
        previous_contact: [0.0; 4],
    }
}

fn stamp_style(
    rule: BrushAccumulation,
    opacity: f32,
    blend_space: BlendSpace,
    blend_mode: BrushBlendMode,
) -> DabStyle {
    DabStyle {
        second_brush: None,
        second_color_tip: None,
        stroke_color: None,
        recursive_opacity: 1.0,
        second_color: [0.; 3],
        random_turn: 0.,
        grain_seed: None,
        mode: DabMode::Paint,
        execution: layer_core::BrushExecution::Dry,
        blend_space,
        tip: BrushTip::AnalyticEllipse,
        tip_colors: Default::default(),
        tip_bounds: Default::default(),
        watercolor_tip: layer_core::WatercolorTip::Round,
        follow_direction: 0.,
        diameter: 48.0,
        spacing: 0.25,
        opacity,
        alpha_locked: false,
        grain: None,
        paper: None,
        rendering: BrushRendering {
            blend_mode,
            accumulation: rule,
            anti_aliasing: true,
            ..Default::default()
        },
        wet_mix: Default::default(),
        transport: None,
        deform: Default::default(),
        blender: Default::default(),
        contact: None,
        full_contacts_cover_end_pose: false,
        liquify: None,
        retouch: None,
        selection: None,
        ordered_stamp: false,
        classic_tip_lod: false,
        sharp_grain: false,
        recursive_mixing: false,
        burnt_edge_blend: BrushBlendMode::Multiply,
        gamma_blend: false,
        native_grain: true,
        grain_ceiling_mapped: false,
        symmetry: None,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_batch(
    target: SourceTarget,
    stroke_id: u64,
    kind: DabBatchKind,
    stroke_start: bool,
    stroke_end: bool,
    first_dab: u32,
    dab_count: u32,
    style: DabStyle,
    extent: [u32; 2],
) -> DabBatch {
    DabBatch {
        preview_end: None,
        stroke_id: StrokeId(stroke_id),
        target,
        kind,
        stroke_start,
        stroke_end,
        held_preview: false,
        first_dab,
        dab_count,
        first_stroke_dab: 0,
        style,
        damage: Rect::from_extent(extent),
    }
}

fn doc_with_color(extent: [u32; 2], color: DocumentColor) -> Document {
    let mut doc = paint_document(extent, "stamp-test");
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color = color;
    doc
}

fn pixel_at(pixels: &[[f32; 4]], width: u32, x: u32, y: u32) -> [f32; 4] {
    pixels[(y * width + x) as usize]
}

fn rgba8_at(bytes: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * width + x) * 4) as usize;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}

fn oracle_analytic_mask(world: [f64; 2], dab: &Dab, no_aa: bool) -> f64 {
    let rx = f64::from(dab.radii[0].max(0.005));
    let ry = f64::from(dab.radii[1].max(0.005));
    let [cos, sin] = [f64::from(dab.rotation[0]), f64::from(dab.rotation[1])];
    let dx = world[0] - f64::from(dab.center.x);
    let dy = world[1] - f64::from(dab.center.y);
    let lx = (dx * cos + dy * sin) / rx;
    let ly = (-dx * sin + dy * cos) / ry;
    let r = lx.hypot(ly);
    let min_r = rx.min(ry);
    let hardness = f64::from(dab.hardness.clamp(0.0, 1.0));
    let edge = if no_aa {
        1.0 - hardness
    } else {
        (1.0 - hardness).max(1.0 / min_r)
    };
    if r >= 1.0 {
        return 0.0;
    }
    let solid = (1.0 - edge).max(0.0);
    if r <= solid {
        return 1.0;
    }
    crate::test_support::round_fade(((1.0 - r) / edge).clamp(0.0, 1.0), edge * min_r)
}

fn oracle_step_color(
    rule: BrushAccumulation,
    state: [f64; 4],
    rgb: [f64; 3],
    w_in: f64,
    cap: f64,
) -> [f64; 4] {
    let w = w_in.clamp(0.0, 1.0);
    if w <= 0.0 {
        return state;
    }
    let a = state[3];
    match rule {
        BrushAccumulation::Uniform => {
            if cap <= a {
                return state;
            }
            let sa = (w * ((cap - a) / (1.0 - a))).clamp(0.0, 1.0);
            let a_next = if w >= 1.0 { cap } else { (a + w * (cap - a)).min(cap) };
            [
                state[0] * (1.0 - sa) + rgb[0] * sa,
                state[1] * (1.0 - sa) + rgb[1] * sa,
                state[2] * (1.0 - sa) + rgb[2] * sa,
                a_next,
            ]
        }
        BrushAccumulation::Max | BrushAccumulation::Capped => {
            if w > a {
                let d = w - a;
                [state[0] + rgb[0] * d, state[1] + rgb[1] * d, state[2] + rgb[2] * d, w]
            } else {
                state
            }
        }
        BrushAccumulation::Gradual => {
            let rem = 1.0 - a;
            let sa = (w * rem).clamp(0.0, 1.0);
            let a_next = (a + sa * rem).clamp(0.0, 1.0);
            [
                state[0] * (1.0 - sa) + rgb[0] * sa,
                state[1] * (1.0 - sa) + rgb[1] * sa,
                state[2] * (1.0 - sa) + rgb[2] * sa,
                a_next,
            ]
        }
        BrushAccumulation::Flow => {
            let a_next = if w >= 1.0 { 1.0 } else { (a + (1.0 - a) * w).clamp(0.0, 1.0) };
            [
                state[0] * (1.0 - w) + rgb[0] * w,
                state[1] * (1.0 - w) + rgb[1] * w,
                state[2] * (1.0 - w) + rgb[2] * w,
                a_next,
            ]
        }
    }
}

fn oracle_stroke_pixel(
    world: [f64; 2],
    rule: BrushAccumulation,
    dabs: &[Dab],
    space: RgbSpace,
    blend_space: BlendSpace,
) -> ([f64; 3], f64) {
    let mut state = [0.0_f64; 4];
    for dab in dabs {
        let m = oracle_analytic_mask(world, dab, false);
        if m <= 0.0 {
            continue;
        }
        let pa = f64::from(dab.color_rgba_linear[3].clamp(0.0, 1.0));
        let flow = f64::from(dab.flow.clamp(0.0, 1.0));
        let (eff_flow, cap) = match rule {
            BrushAccumulation::Uniform => (flow, pa),
            _ => (flow * pa, 1.0),
        };
        let rgb = [
            f64::from(dab.color_rgba_linear[0]),
            f64::from(dab.color_rgba_linear[1]),
            f64::from(dab.color_rgba_linear[2]),
        ];
        let rgb = if blend_space == BlendSpace::Perceptual {
            rgb.map(|c| space.encode(c))
        } else {
            rgb
        };
        state = oracle_step_color(rule, state, rgb, eff_flow * m, cap);
    }
    let pigment = if state[3] > 1e-6 {
        [state[0] / state[3], state[1] / state[3], state[2] / state[3]]
    } else {
        [0.0; 3]
    };
    (pigment, state[3])
}

#[test]
fn prediction_promotion_drops_cleanly_and_same_mode_preview_uses_independent_pool() {
    let extent = [1024, 256];
    let doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    let committed_dabs = [
        make_dab([32.0, 32.0], 18.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0),
        make_dab([800.0, 32.0], 18.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0),
    ];
    let b1 = make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &committed_dabs,
            dab_batches: &[b1],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
    let committed_slots = r.stamp.active_slots();

    let preview_promote = [make_dab([40.0, 32.0], 18.0, [0.0, 0.0, 1.0, 1.0], 0.5, 1.0)];
    let bp1 = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &preview_promote,
            dab_batches: &[bp1],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    {
        let active = r.stamp.active.as_ref().unwrap();
        assert_eq!(active.storage, StorageMode::Scalar);
        assert!(active.preview_slots.is_empty());
        assert_eq!(r.stamp.active_slots(), committed_slots);
        assert!(r.stamp.pools[StorageMode::ColorSdr.index()].is_none());
    }

    let preview_same = [make_dab([824.0, 32.0], 18.0, [1.0, 0.0, 0.0, 1.0], 0.5, 1.0)];
    let bp2 = make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &preview_same,
            dab_batches: &[bp2],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_slots(), committed_slots);
    let live_preview = r.readback_srgb_rgba8().unwrap();
    let p_far_live = rgba8_at(&live_preview, extent[0], 824, 32);
    assert!(p_far_live[0] > 100 && p_far_live[3] > 80);

    let commit_blue = [make_dab([48.0, 32.0], 18.0, [0.0, 0.0, 1.0, 1.0], 0.5, 1.0)];
    let b2 = make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 1, style, extent);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &commit_blue,
            dab_batches: &[b2],
            ..packet(doc.scene(), extent)
        },
    );
    complete(&r);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.active_slots(), 0);
    assert!(r.stamp.storage_bytes() > 0);

    let final_img = r.readback_srgb_rgba8().unwrap();
    let p_near = rgba8_at(&final_img, extent[0], 40, 32);
    let p_far = rgba8_at(&final_img, extent[0], 800, 32);
    let p_far_cleared = rgba8_at(&final_img, extent[0], 824, 32);
    assert!(p_near[0] > 100 && p_near[2] > 100);
    assert!(p_far[0] > 240 && p_far[2] < 10);
    assert_eq!(p_far_cleared[3], 0);
}

#[test]
fn pen_up_admits_all_earlier_slices_in_same_packet() {
    let extent = [512, 256];
    let doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    let dabs = [
        make_dab([64.0, 64.0], 20.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0),
        make_dab([384.0, 64.0], 20.0, [0.0, 1.0, 0.0, 1.0], 1.0, 1.0),
    ];
    let batches = [
        make_batch(tid, 10, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent),
        make_batch(tid, 10, DabBatchKind::Persistent, false, true, 1, 1, style, extent),
    ];
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &dabs,
            dab_batches: &batches,
            ..packet(doc.scene(), extent)
        },
    );
    let img = r.readback_srgb_rgba8().unwrap();
    let a = rgba8_at(&img, extent[0], 64, 64);
    let b = rgba8_at(&img, extent[0], 384, 64);
    assert!(a[0] > 240 && a[1] < 10 && a[3] == 255);
    assert!(b[1] > 240 && b[0] < 10 && b[3] == 255);
}

#[test]
fn cooperative_merge_cancellation_and_atomic_publication_error() {
    let extent = [1536, 1536];
    let doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    let grid_dabs = |color: [f32; 4]| -> Vec<Dab> {
        (0..6)
            .flat_map(|row| {
                (0..6).map(move |col| {
                    make_dab(
                        [col as f32 * 256.0 + 128.0, row as f32 * 256.0 + 128.0],
                        40.0,
                        color,
                        1.0,
                        1.0,
                    )
                })
            })
            .collect()
    };
    let base_dabs = grid_dabs([0.0, 1.0, 0.0, 1.0]);
    let base_batch = make_batch(
        tid,
        1,
        DabBatchKind::Persistent,
        true,
        true,
        0,
        base_dabs.len() as u32,
        style.clone(),
        extent,
    );
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &base_dabs,
            dab_batches: &[base_batch],
            ..packet(doc.scene(), extent)
        },
    );
    let before = r.readback_srgb_rgba8().unwrap();

    let red_dabs = grid_dabs([1.0, 0.0, 0.0, 1.0]);
    let red_batch = make_batch(
        tid,
        2,
        DabBatchKind::Persistent,
        true,
        true,
        0,
        red_dabs.len() as u32,
        style.clone(),
        extent,
    );
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &red_dabs,
            dab_batches: std::slice::from_ref(&red_batch),
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r.stamp.merge_pending());
    assert!(r.has_pending_submission());
    r.set_stamp_display(layer_render::StampDisplay {
        hidden: Some(StrokeId(2)),
    });
    r.poll_pending(packet(doc.scene(), extent).view).unwrap();
    complete(&r);
    assert_eq!(r.readback_srgb_rgba8().unwrap(), before);
    while r.has_pending_submission() || r.stamp.merge_pending() {
        complete(&r);
        r.poll_pending(packet(doc.scene(), extent).view).unwrap();
    }
    assert_eq!(r.readback_srgb_rgba8().unwrap(), before);
    r.set_stamp_display(layer_render::StampDisplay::default());
    submit_settled(&mut r, packet(doc.scene(), extent));
    assert_ne!(r.readback_srgb_rgba8().unwrap(), before);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.active_slots(), 0);

    let red_batch2 = DabBatch { stroke_id: StrokeId(3), ..red_batch.clone() };
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &red_dabs,
            dab_batches: &[red_batch2],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r.stamp.merge_pending());
    r.raster.as_mut().unwrap().targets.get_mut(&tid).unwrap().contents.select(Arc::new(layer_core::raster::RasterData::default()));
    let mut err = Ok(());
    while err.is_ok() && r.stamp.merge_pending() {
        complete(&r);
        err = r.poll_pending(packet(doc.scene(), extent).view);
    }
    assert!(err.is_err());
    assert!(!r.stamp.merge_pending());
    assert!(!r.has_stamp_overlay(tid));
    complete(&r);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.active_slots(), 0);

    let mut r2 = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    submit_settled(
        &mut r2,
        FramePacket {
            dabs: &base_dabs,
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                true,
                true,
                0,
                base_dabs.len() as u32,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    );
    submit_ready(
        &mut r2,
        FramePacket {
            dabs: &red_dabs,
            dab_batches: &[make_batch(
                tid,
                4,
                DabBatchKind::Persistent,
                true,
                true,
                0,
                red_dabs.len() as u32,
                style,
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r2.stamp.merge_pending());
    let ids_before: Vec<([u32; 2], usize)> = r2
        .paint_layers
        .iter()
        .find(|l| l.id == tid)
        .unwrap()
        .pages
        .iter()
        .map(|p| (p.coordinate, p.primary.allocation_identity()))
        .collect();
    let mut enc = submission::CommandEncoder::new(&r2.device, &Default::default());
    while r2.stamp.merge_pending() {
        r2.step_stamp_merge(&mut enc).unwrap();
    }
    assert!(!r2.stamp.merge_pending());
    r2.uploads.finish(&enc);
    enc.submit(&r2.queue);
    complete(&r2);
    r2.stamp.reclaim_completed();
    assert_eq!(r2.stamp.active_slots(), 0);

    submit_ready(
        &mut r2,
        FramePacket {
            dabs: &red_dabs,
            dab_batches: &[make_batch(
                tid,
                5,
                DabBatchKind::Persistent,
                true,
                true,
                0,
                red_dabs.len() as u32,
                stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r2.stamp.merge_pending());
    let ids_mid: Vec<([u32; 2], usize)> = r2
        .paint_layers
        .iter()
        .find(|l| l.id == tid)
        .unwrap()
        .pages
        .iter()
        .map(|p| (p.coordinate, p.primary.allocation_identity()))
        .collect();
    assert_ne!(ids_mid, ids_before);
    let done = r2.stamp.merging.take().unwrap();
    assert!(!done.destinations.is_empty());
    r2.raster = None;
    let sub = done.stroke.last_submission.clone().unwrap();
    let commit_err = r2.commit_stamp_merge(done, sub);
    assert!(commit_err.is_err());
    let ids_after: Vec<([u32; 2], usize)> = r2
        .paint_layers
        .iter()
        .find(|l| l.id == tid)
        .unwrap()
        .pages
        .iter()
        .map(|p| (p.coordinate, p.primary.allocation_identity()))
        .collect();
    assert_eq!(ids_after, ids_mid);
    complete(&r2);
    r2.stamp.reclaim_completed();
    assert_eq!(r2.stamp.active_slots(), 0);
}

#[test]
fn varying_color_uniform_preserves_opaque_and_near_one_without_epsilon_bias() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let style = stamp_style(BrushAccumulation::Uniform, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    let dabs = [
        make_dab([64.0, 64.0], 20.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0),
        make_dab([64.0, 64.0], 20.0, [0.0, 0.0, 1.0, 1.0], 1.0, 1.0),
    ];
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);
    assert!(px[0] > 0.99 && px[2] < 0.01 && px[3] > 0.99, "opaque red preserved: {px:?}");

    let near_one = f32::from_bits(1.0_f32.to_bits() - 1);
    let dabs_f32 = [
        make_dab([32.0, 32.0], 16.0, [1.0, 0.0, 0.0, near_one], 1.0, 1.0),
        make_dab([32.0, 32.0], 16.0, [0.0, 0.0, 1.0, 1.0], 1.0, 1.0),
        make_dab([96.0, 96.0], 8.0, [100000.0, 0.0, 0.0, 1.0], 1.0, 1.0),
    ];
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &dabs_f32,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, 3, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px_near = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32);
    assert!(px_near.iter().all(|v| v.is_finite()), "finite result: {px_near:?}");
    assert!(px_near[2] > 0.99 && px_near[0] < 0.01 && px_near[3] > 0.99, "exact blue without epsilon bias: {px_near:?}");
}

#[test]
fn live_stamp_resolves_over_watercolor_wetness_and_matches_merged() {
    let extent = [256, 256];
    let mut doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();

    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    let watercolor = layer_core::raster::RasterWatercolor { wet_edge: 0.72, burnt_edge: 0.18, edge_width: 10. };
    let wet = RasterRevision::backed(crate::layer_tests::wet_fixture::wet_raster(
        doc.composition().color,
        watercolor,
        [[0, 0]],
        [26, 51, 204, 179],
        220,
        |x, y| (x as f32 + 0.5 - 128.).hypot(y as f32 + 0.5 - 128.) < 48.,
    ));
    let SourceTarget::Paint(handle) = tid else { unreachable!() };
    doc.artwork.paint.get_mut(handle).unwrap().raster = wet.clone();
    submit_settled(
        &mut r,
        FramePacket {
            restore_rasters: &[(tid, wet)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(r.paint_layers[0].watercolor.is_some());
    let before = r.readback_srgb_rgba8().unwrap();

    let paint_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let paint_dab = make_dab([128.0, 128.0], 24.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[paint_dab],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, paint_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let live_paint = r.readback_srgb_rgba8().unwrap();
    assert_ne!(live_paint, before);

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, paint_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let merged_paint = r.readback_srgb_rgba8().unwrap();
    assert_eq!(live_paint, merged_paint);

    let mut erase_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    erase_style.mode = DabMode::Erase;
    let erase_dab = make_dab([128.0, 128.0], 18.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[erase_dab],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, false, 0, 1, erase_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let live_erase = r.readback_srgb_rgba8().unwrap();
    assert_ne!(live_erase, merged_paint);

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, false, true, 0, 0, erase_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let merged_erase = r.readback_srgb_rgba8().unwrap();
    assert_eq!(live_erase, merged_erase);
}

mod ink_box;
mod ordered_tip;
mod squashed_tip;

#[test]
fn alpha_threshold_smooth_with_aa_and_hard_without_aa_on_paint_and_mask() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };

    for is_mask in [false, true] {
        let mut doc = doc_with_color(extent, color);
        let paint_tid = target(&doc);
        let tid = if is_mask {
            let mut mask = reveal_all(extent, [0, 0]);
            mask.source.default_coverage = 0.0;
            set_mask(&mut doc, mask);
            SourceTarget::Coverage(mask_snapshot(&doc).target)
        } else {
            paint_tid
        };
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        if is_mask {
            let fill = make_dab([64.0, 64.0], 96.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
            let fill_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            submit_settled(
                &mut r,
                FramePacket {
                    dabs: &[fill],
                    dab_batches: &[make_batch(paint_tid, 1, DabBatchKind::Persistent, true, true, 0, 1, fill_style, extent)],
                    ..packet(doc.scene(), extent)
                },
            );
        }
        let dab = make_dab([64.0, 64.0], 44.0, [1.0, 0.2, 0.1, 1.0], 1.0, 0.0);

        let mut aa_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        aa_style.rendering.alpha_threshold = 0.45;
        aa_style.rendering.anti_aliasing = true;
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[dab],
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, 1, aa_style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let aa_px = canonical_pixels(&mut r);
        let aa_mid = aa_px.iter().filter(|p| p[3] > 0.05 && p[3] < 0.40).count();
        assert!(aa_mid > 0, "is_mask={is_mask}: anti-aliased threshold must produce ramp pixels");

        let mut r_hard = WgpuRasterizer::new_native_headless(color).unwrap();
        if is_mask {
            let fill = make_dab([64.0, 64.0], 96.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
            let fill_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            submit_settled(
                &mut r_hard,
                FramePacket {
                    dabs: &[fill],
                    dab_batches: &[make_batch(paint_tid, 1, DabBatchKind::Persistent, true, true, 0, 1, fill_style, extent)],
                    ..packet(doc.scene(), extent)
                },
            );
        }
        let mut hard_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        hard_style.rendering.alpha_threshold = 0.45;
        hard_style.rendering.anti_aliasing = false;
        submit_settled(
            &mut r_hard,
            FramePacket {
                dabs: &[dab],
                dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, true, 0, 1, hard_style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let hard_px = canonical_pixels(&mut r_hard);
        let hard_mid = hard_px.iter().filter(|p| p[3] > 0.01 && p[3] < 0.44).count();
        assert_eq!(hard_mid, 0, "is_mask={is_mask}: hard threshold must leave no intermediate alpha");
    }
}

mod ordered_grain;

#[test]
fn ordered_grain_sharp_gradation_bleed_and_blend_modes_match_equations() {
    use ordered_tip::{close, ordered, sample};
    let id_uni = AssetId::from("test:g1-uni");
    let id_grad = AssetId::from("test:g1-grad");
    let id_hi = AssetId::from("test:g1-hi512");
    let mut style = ordered(BrushAccumulation::Flow);
    style.grain = Some(BrushGrain {
        placement: GrainPlacement::PerStroke, depth: 1.0, scale: 1.0, mode: GrainBlendMode::Multiply,
        texture: Some(id_uni.clone()), ..Default::default()
    });
    style.sharp_grain = true;
    let d0 = make_dab([32.5; 2], 16.0, [1.0; 4], 1.0, 1.0);
    let uni_px = sample(style.clone(), &[d0], Some((&id_uni, 256, &vec![128u8; 256 * 256])));
    close(pixel_at(&uni_px, 64, 32, 32)[3], 128.0 / 255.0);
    close(pixel_at(&uni_px, 64, 35, 34)[3], 128.0 / 255.0);

    let mut non_uni = vec![128u8; 256 * 256];
    non_uni[0] = 120;
    let mut noisy_style = style.clone();
    noisy_style.grain.as_mut().unwrap().texture = Some(id_grad.clone());
    let noisy_px = sample(noisy_style, &[d0], Some((&id_grad, 256, &non_uni)));
    let diffs = (28..36).any(|x| (pixel_at(&noisy_px, 64, x, 32)[3] - 128.0 / 255.0).abs() > 0.01);
    assert!(diffs, "non-uniform 256 sharp grain must apply cell noise");

    let hi: Vec<u8> = (0..512 * 512).map(|i| if (i % 512) < 256 { 40 } else { 220 }).collect();
    let mut hi_style = style.clone();
    hi_style.grain.as_mut().unwrap().texture = Some(id_hi.clone());
    hi_style.grain.as_mut().unwrap().scale = 0.25;
    let hi_px = sample(hi_style, &[d0], Some((&id_hi, 512, &hi)));
    let vals: Vec<f32> = (24..40).map(|x| pixel_at(&hi_px, 64, x, 32)[3]).collect();
    assert!(vals.iter().all(|&a| (a - 40.0 / 255.0).abs() < 0.02 || (a - 220.0 / 255.0).abs() < 0.02),
        "512 sharp grain must point-sample without blending across edge: {vals:?}");

    let mut grad_style = ordered(BrushAccumulation::Flow);
    grad_style.rendering.anti_aliasing = false;
    let mut dg = make_dab([32.5, 32.5], 16.0, [1.0; 4], 1.0, 1.0);
    dg.previous_contact[0] = 0.25;
    let gpx = sample(grad_style.clone(), &[dg], None);
    let r = layer_render::ordered_analytic_radius(16.0, 1.0, 1.0, true);
    let ghalf = 0.5 * r / (r + std::f32::consts::FRAC_1_SQRT_2);
    for dy in [-6i32, 0, 6] {
        let g = 1.0 - 0.5 * (1.0 - ((dy as f32 / r) * ghalf + 0.5).clamp(0.0, 1.0));
        close(pixel_at(&gpx, 64, 32, (32 + dy) as u32)[3], g * g * g);
    }

    let mut db = make_dab([32.5, 32.5], 16.0, [1.0; 4], 1.0, 1.0);
    db.material[3] = 0.25;
    db.contact[3] = 0.5;
    let bpx = sample(grad_style, &[db], None);
    let expected_bleed = (3.0 - 2.0 / 1.0_f32.sqrt()).clamp(0.0, 1.0);
    close(pixel_at(&bpx, 64, 32, 32)[3], expected_bleed);

    let mode_alpha = |mode| {
        let mut st = ordered(BrushAccumulation::Flow);
        st.grain = Some(BrushGrain {
            placement: GrainPlacement::PerStroke, depth: 0.5, scale: 1.0, mode,
            texture: Some(id_uni.clone()), ..Default::default()
        });
        let d = make_dab([32.5; 2], 16.0, [1.0; 4], 0.6, 1.0);
        let px = sample(st, &[d], Some((&id_uni, 256, &vec![51u8; 256 * 256])));
        pixel_at(&px, 64, 32, 32)[3]
    };
    close(mode_alpha(GrainBlendMode::Subtract), 0.5 * 0.6 + 0.5 * (0.6 - 0.2));
    close(mode_alpha(GrainBlendMode::PassThrough), 0.6);
    close(mode_alpha(GrainBlendMode::Difference), 0.5 * 0.6 + 0.5 * 0.4);
    close(mode_alpha(GrainBlendMode::LinearBurn), 0.5 * 0.6 + 0.5 * 0.0);
}

#[test]
fn grain_repeats_beyond_tile_boundary_and_honors_zero_base_depth_mapped_material() {
    let extent = [256, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();

    let grain_id = AssetId::from("test:stamp-grain-stripe");
    let grain_bytes: Vec<u8> = (0..32)
        .flat_map(|_| (0..32).map(|x| if x < 16 { 0u8 } else { 255u8 }))
        .collect();
    r.prepare_asset(
        &grain_id,
        HostImage {
            width: 32,
            height: 32,
            stride: 32,
            format: PixelFormat::R8Unorm,
            bytes: &grain_bytes,
        },
    )
    .unwrap();

    for placement in [GrainPlacement::CanvasFixed, GrainPlacement::PerStroke] {
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.grain = Some(BrushGrain {
            depth: 1.0,
            texture: Some(grain_id.clone()),
            scale: 1.0,
            rotation_radians: 0.0,
            placement,
            invert: false,
            ..Default::default()
        });
        let mut d = make_dab([128.0, 32.0], 110.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
        d.material[0] = 1.0;
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[d],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let px = canonical_pixels(&mut r);
        for x in 32..64u32 {
            let a0 = pixel_at(&px, extent[0], x, 32)[3];
            let a1 = pixel_at(&px, extent[0], x + 32, 32)[3];
            let a2 = pixel_at(&px, extent[0], x + 64, 32)[3];
            let a3 = pixel_at(&px, extent[0], x + 96, 32)[3];
            assert!((a0 - a1).abs() < 1e-3 && (a0 - a2).abs() < 1e-3 && (a0 - a3).abs() < 1e-3, "{placement:?} x={x}: {a0} {a1} {a2} {a3}");
        }
        let min_a = (32..96u32).map(|x| pixel_at(&px, extent[0], x, 32)[3]).fold(1.0_f32, f32::min);
        let max_a = (32..96u32).map(|x| pixel_at(&px, extent[0], x, 32)[3]).fold(0.0_f32, f32::max);
        assert!(min_a < 0.05 && max_a > 0.95, "{placement:?}: min={min_a} max={max_a}");
    }

    let mut zero_base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    zero_base_style.grain = Some(BrushGrain {
        depth: 0.0,
        texture: Some(grain_id.clone()),
        scale: 1.0,
        rotation_radians: 0.0,
        placement: GrainPlacement::CanvasFixed,
        invert: false,
        ..Default::default()
    });
    let mut mapped = make_dab([128.0, 32.0], 100.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
    mapped.material[0] = 1.0;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[mapped],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, 1, zero_base_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    let min_a = (40..104u32).map(|x| pixel_at(&px, extent[0], x, 32)[3]).fold(1.0_f32, f32::min);
    let max_a = (40..104u32).map(|x| pixel_at(&px, extent[0], x, 32)[3]).fold(0.0_f32, f32::max);
    assert!(min_a < 0.05 && max_a > 0.95, "zero base depth with mapped material[0]=1 must apply grain: min={min_a} max={max_a}");

    let tip_id = AssetId::from("test:stamp-tip-clamped");
    let tip_bytes = vec![255u8; 32 * 32];
    r.prepare_asset(
        &tip_id,
        HostImage {
            width: 32,
            height: 32,
            stride: 32,
            format: PixelFormat::R8Unorm,
            bytes: &tip_bytes,
        },
    )
    .unwrap();
    let mut tip_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    tip_style.tip = BrushTip::Mask(tip_id);
    let tip_dab = make_dab([64.0, 32.0], 16.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[tip_dab],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, true, 0, 1, tip_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    assert!(pixel_at(&px, extent[0], 64, 32)[3] > 0.95);
    assert_eq!(pixel_at(&px, extent[0], 128, 32)[3], 0.0);
}

mod ordered_accumulation;

#[test]
fn slot_pool_respects_max_slots_without_overflow_or_leak() {
    let r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let mut pool = SlotPool::with_max_slots(&r.device, &r.raster_tiers.paint, StorageMode::ColorF32, 8);
    assert_eq!(pool.max_slots(), 8);
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let mut slots = pool.alloc_many(&r.device, &mut enc, 8).unwrap();
    assert_eq!(pool.active_slots(), 8);
    assert_eq!(pool.storage_bytes(), 8 * StorageMode::ColorF32.slot_bytes());
    assert!(matches!(pool.alloc_many(&r.device, &mut enc, 1), Err(GpuRasterError::StrokeMemory)));
    pool.retire(None, slots.drain(..2).collect());
    assert_eq!(pool.active_slots(), 6);
    slots.extend(pool.alloc_many(&r.device, &mut enc, 2).unwrap());
    assert!(matches!(pool.alloc_many(&r.device, &mut enc, 1), Err(GpuRasterError::StrokeMemory)));
    pool.retire(None, slots);
    assert_eq!(pool.active_slots(), 0);
}

#[test]
fn sparse_diagonal_skips_off_diagonal_pages_and_stamp_frame_skips_legacy_dab_upload() {
    let extent = [768, 768];
    let doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);

    let dabs = [
        make_dab([32.0, 32.0], 14.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0),
        make_dab([736.0, 736.0], 14.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(r.dab_upload.is_empty());
    assert!(r.stamp_overlay_touches(tid, [0, 0]));
    assert!(r.stamp_overlay_touches(tid, [2, 2]));
    assert!(!r.stamp_overlay_touches(tid, [1, 1]));
    assert!(!r.stamp_overlay_touches(tid, [2, 0]));
    assert!(!r.stamp_overlay_touches(tid, [0, 2]));

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let layer = r.paint_layers.iter().find(|l| l.id == tid).unwrap();
    assert!(layer.pages.iter().any(|p| p.coordinate == [0, 0]));
    assert!(layer.pages.iter().any(|p| p.coordinate == [2, 2]));
    assert!(!layer.pages.iter().any(|p| p.coordinate == [2, 0]));
    assert!(!layer.pages.iter().any(|p| p.coordinate == [0, 2]));
}

mod ordered_edges;

#[test]
fn oracle_matches_gpu_across_rules_spaces_modes_selection_edges_and_hdr_promotion() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let mut doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();

    for rule in [
        BrushAccumulation::Flow,
        BrushAccumulation::Uniform,
        BrushAccumulation::Max,
        BrushAccumulation::Gradual,
    ] {
        for blend_space in [BlendSpace::Linear, BlendSpace::Perceptual] {
            let dabs = [
                make_dab([56.0, 64.0], 26.0, [0.85, 0.25, 0.15, 0.6], 0.55, 0.35),
                make_dab([72.0, 64.0], 26.0, [0.15, 0.70, 0.90, 0.85], 0.65, 0.45),
                make_dab([64.0, 58.0], 20.0, [0.30, 0.80, 0.20, 0.45], 0.40, 0.60),
            ];
            let style = stamp_style(rule, 0.75, blend_space, BrushBlendMode::Normal);
            submit_settled(
                &mut r,
                FramePacket {
                    reset_layers: true,
                    dabs: &dabs,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 3, style, extent)],
                    ..packet(doc.scene(), extent)
                },
            );
            let px = canonical_pixels(&mut r);
            let mut max_err = 0.0_f64;
            for y in (32..96u32).step_by(4) {
                for x in (28..100u32).step_by(4) {
                    let (pigment, a) = oracle_stroke_pixel(
                        [f64::from(x) + 0.5, f64::from(y) + 0.5],
                        rule,
                        &dabs,
                        color.space,
                        blend_space,
                    );
                    let a_eff = (a * 0.75).clamp(0.0, 1.0);
                    let expected = if a_eff <= 0.0 {
                        [0.0; 4]
                    } else if blend_space == BlendSpace::Perceptual {
                        let dec = pigment.map(|c| color.space.decode(c));
                        [dec[0] * a_eff, dec[1] * a_eff, dec[2] * a_eff, a_eff]
                    } else {
                        [pigment[0] * a_eff, pigment[1] * a_eff, pigment[2] * a_eff, a_eff]
                    };
                    let got = pixel_at(&px, extent[0], x, y);
                    for c in 0..4 {
                        max_err = max_err.max((f64::from(got[c]) - expected[c]).abs());
                    }
                }
            }
            assert!(max_err < 1e-3, "{rule:?} {blend_space:?}: max_err={max_err}");
        }
    }

    let bg_dab = make_dab([64.0, 64.0], 56.0, [0.4, 0.5, 0.6, 0.5], 1.0, 1.0);
    let base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    for blend_mode in [
        BrushBlendMode::Normal,
        BrushBlendMode::Multiply,
        BrushBlendMode::Screen,
        BrushBlendMode::Overlay,
        BrushBlendMode::SoftLight,
        BrushBlendMode::ColorBurn,
        BrushBlendMode::Luminosity,
        BrushBlendMode::Hue,
    ] {
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[bg_dab],
                dab_batches: &[make_batch(tid, 10, DabBatchKind::Persistent, true, true, 0, 1, base_style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let style = stamp_style(BrushAccumulation::Flow, 0.8, BlendSpace::Linear, blend_mode);
        let fg = make_dab([64.0, 64.0], 24.0, [0.8, 0.3, 0.2, 1.0], 1.0, 1.0);
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &[fg],
                dab_batches: &[make_batch(tid, 11, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        let live = canonical_pixels(&mut r);
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, 11, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let merged = canonical_pixels(&mut r);
        assert_eq!(live, merged, "blend_mode={blend_mode:?} live != merged");
    }

    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[bg_dab],
            dab_batches: &[make_batch(tid, 12, DabBatchKind::Persistent, true, true, 0, 1, base_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let behind = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Behind);
    let fg = make_dab([64.0, 64.0], 24.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[fg],
            dab_batches: &[make_batch(tid, 13, DabBatchKind::Persistent, true, true, 0, 1, behind, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px_behind = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);
    assert!((px_behind[0] - (0.4 * 0.5 + 1.0 * 0.5)).abs() < 1e-3, "behind: {px_behind:?}");
    assert!((px_behind[3] - 1.0).abs() < 1e-3);

    occurrence_mut(&mut doc).alpha_locked = true;
    let mut locked_erase = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    locked_erase.mode = DabMode::Erase;
    locked_erase.alpha_locked = true;
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[fg],
            dab_batches: &[make_batch(tid, 14, DabBatchKind::Persistent, true, true, 0, 1, locked_erase, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px_locked = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);
    assert_eq!(px_locked, px_behind);
    occurrence_mut(&mut doc).alpha_locked = false;

    for feathered in [false, true] {
        let sel = if feathered {
            let mut words = Vec::with_capacity((extent[0] / 4 * extent[1]) as usize);
            for y in 0..extent[1] {
                for wx in 0..(extent[0] / 4) {
                    let mut b = [0u8; 4];
                    for k in 0..4u32 {
                        let x = wx * 4 + k;
                        b[k as usize] = if (40..88).contains(&x) && (40..88).contains(&y) {
                            if x == 40 { 128 } else { 255 }
                        } else {
                            0
                        };
                    }
                    words.push(u32::from_le_bytes(b));
                }
            }
            Selection::pixels(Arc::new(
                layer_core::SelectionPixels::bytes(extent, [40, 40, 88, 88], words).unwrap(),
            ))
        } else {
            Selection::polygon(vec![
                Point { x: 40.0, y: 40.0 },
                Point { x: 88.0, y: 40.0 },
                Point { x: 88.0, y: 88.0 },
                Point { x: 40.0, y: 88.0 },
            ])
            .unwrap()
        };
        let mut sel_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sel_style.selection = Some(Arc::new(sel));
        let wide = make_dab([64.0, 64.0], 60.0, [1.0, 0.5, 0.0, 1.0], 1.0, 1.0);
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[wide],
                dab_batches: &[make_batch(tid, 15, DabBatchKind::Persistent, true, true, 0, 1, sel_style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let px = canonical_pixels(&mut r);
        assert!(pixel_at(&px, extent[0], 64, 64)[3] > 0.95);
        assert_eq!(pixel_at(&px, extent[0], 10, 10)[3], 0.0);
        if feathered {
            let border = pixel_at(&px, extent[0], 40, 64)[3];
            assert!((border - (128.0 / 255.0)).abs() < 0.02, "feathered selection border: {border}");
        }
    }

    let hdr_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let s1 = [make_dab([24.0, 64.0], 12.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0)];
    let s2 = [make_dab([48.0, 64.0], 12.0, [0.1, 0.3, 0.9, 1.0], 1.0, 1.0)];
    let s3 = [make_dab([76.0, 64.0], 12.0, [-0.15, 0.7, 1.9, 1.0], 1.0, 1.0)];
    let s4 = [make_dab([104.0, 64.0], 12.0, [100000.0, 0.2, 0.5, 1.0], 1.0, 1.0)];
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &s1,
            dab_batches: &[make_batch(tid, 17, DabBatchKind::Persistent, true, false, 0, 1, hdr_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &s2,
            dab_batches: &[make_batch(tid, 17, DabBatchKind::Persistent, false, false, 0, 1, hdr_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::ColorSdr);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &s3,
            dab_batches: &[make_batch(tid, 17, DabBatchKind::Persistent, false, false, 0, 1, hdr_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::ColorHdr16);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &s4,
            dab_batches: &[make_batch(tid, 17, DabBatchKind::Persistent, false, true, 0, 1, hdr_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px_hdr = canonical_pixels(&mut r);
    assert!((pixel_at(&px_hdr, extent[0], 24, 64)[0] - 0.8).abs() < 1e-3);
    assert!((pixel_at(&px_hdr, extent[0], 48, 64)[2] - 0.9).abs() < 1e-3);
    let p_hdr16 = pixel_at(&px_hdr, extent[0], 76, 64);
    assert!((p_hdr16[0] - (-0.15)).abs() < 1e-2 && (p_hdr16[2] - 1.9).abs() < 1e-2);
    let p_f32 = pixel_at(&px_hdr, extent[0], 104, 64);
    assert!((p_f32[0] - 100000.0).abs() < 1.0);
}

mod colored_tip;
mod ordered_preview;
mod second_brush;
mod wet_edge;
mod wet_merge;
mod pull;
mod blocks;
mod press;
mod tip_level;

#[test]
fn live_resolve_equals_merged_exactly_across_depths_and_masks() {
    let extent = [128, 128];
    for (depth, wet_edge) in [SampleDepth::U8, SampleDepth::U16, SampleDepth::F16, SampleDepth::F32].into_iter().flat_map(|depth| [(depth, 0.0), (depth, 0.6)]) {
        let color = DocumentColor { space: RgbSpace::Srgb, depth };
        let doc = doc_with_color(extent, color);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 0.7, BlendSpace::Perceptual, BrushBlendMode::Multiply);
        style.rendering.wet_edge = wet_edge;
        let bg = make_dab([64.0, 64.0], 50.0, [0.7, 0.5, 0.3, 0.8], 1.0, 0.5);
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[bg],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let dabs = [
            make_dab([54.0, 64.0], 24.0, [0.2, 0.6, 0.9, 0.8], 0.7, 0.4),
            make_dab([74.0, 64.0], 24.0, [0.9, 0.3, 0.2, 0.6], 0.5, 0.3),
        ];
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        let live = canonical_pixels(&mut r);
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let merged = canonical_pixels(&mut r);
        assert_eq!(live, merged, "{color:?}: live != merged");
    }

    for default_cov in [0.0_f32, 0.5, 1.0] {
        for (mode, wet_edge) in [(DabMode::Paint, 0.0), (DabMode::Paint, 0.6), (DabMode::Erase, 0.0), (DabMode::Erase, 0.6)] {
            let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
            let mut doc = doc_with_color(extent, color);
            let mut mask = reveal_all(extent, [0, 0]);
            mask.source.default_coverage = default_cov;
            set_mask(&mut doc, mask);
            let paint_tid = target(&doc);
            let mask_tid = SourceTarget::Coverage(mask_snapshot(&doc).target);
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            let fill = make_dab([64.0, 64.0], 96.0, [0.8, 0.4, 0.2, 1.0], 1.0, 1.0);
            submit_settled(
                &mut r,
                FramePacket {
                    dabs: &[fill],
                    dab_batches: &[make_batch(paint_tid, 1, DabBatchKind::Persistent, true, true, 0, 1, stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal), extent)],
                    ..packet(doc.scene(), extent)
                },
            );
            let mut mask_style = stamp_style(BrushAccumulation::Flow, 0.75, BlendSpace::Linear, BrushBlendMode::Normal);
            mask_style.mode = mode;
            mask_style.rendering.wet_edge = wet_edge;
            let mdab = make_dab([64.0, 64.0], 30.0, [1.0, 1.0, 1.0, 1.0], 0.8, 0.4);
            submit_ready(
                &mut r,
                FramePacket {
                    dabs: &[mdab],
                    dab_batches: &[make_batch(mask_tid, 2, DabBatchKind::Persistent, true, false, 0, 1, mask_style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            let live = canonical_pixels(&mut r);
            submit_settled(
                &mut r,
                FramePacket {
                    dabs: &[],
                    dab_batches: &[make_batch(mask_tid, 2, DabBatchKind::Persistent, false, true, 0, 0, mask_style, extent)],
                    ..packet(doc.scene(), extent)
                },
            );
            let merged = canonical_pixels(&mut r);
            assert_eq!(live, merged, "mask default_cov={default_cov} {mode:?}: live != merged");
        }
    }
}

#[test]
fn request_brush_stamp_serves_moved_stamp_presets() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let bounds = Rect::from_extent([128, 128]);
    for (id, preset) in [
        DefaultBrushPreset::Eraser,
        DefaultBrushPreset::Paintbrush,
        DefaultBrushPreset::Spray,
        DefaultBrushPreset::MultiplyGlaze,
        DefaultBrushPreset::Airbrush,
        DefaultBrushPreset::Marker,
        DefaultBrushPreset::DualTexture,
    ]
    .into_iter()
    .enumerate()
    {
        let mut brush = stamp_brush(preset);
        brush.diameter = 48.0;
        let tool = if preset == DefaultBrushPreset::Eraser {
            StrokeTool::Eraser
        } else {
            StrokeTool::Brush
        };
        let style = DabStyle::for_brush(&brush, tool);
        assert!(style.is_stamp());
        let dabs = vec![
            make_dab([48.0, 64.0], 20.0, [0.1, 0.2, 0.3, 1.0], 0.8, brush.hardness),
            make_dab([80.0, 64.0], 20.0, [0.1, 0.2, 0.3, 1.0], 0.8, brush.hardness),
        ];
        let req = BrushStampRequest {
            style,
            dabs,
            bounds,
            shape_strength: None,
            size: [128, 128],
            colored_ground: None,
            pad: false,
        };
        let req_id = id as u64 + 1;
        let deadline = Instant::now() + Duration::from_secs(15);
        while !r.request_brush_stamp(req_id, &req).unwrap() {
            assert!(Instant::now() < deadline, "{preset:?} preview compile timeout");
            std::thread::sleep(Duration::from_millis(1));
        }
        let img = loop {
            if let Some(res) = r.take_brush_stamp() {
                break res.unwrap();
            }
            assert!(Instant::now() < deadline, "{preset:?} preview readback timeout");
            std::thread::sleep(Duration::from_millis(1));
        };
        assert_eq!((img.request_id, img.width, img.height), (req_id, 128, 128));
        assert!(img.bytes.iter().any(|&a| a > 0), "{preset:?} stamp preview must be non-empty");
    }
}

#[test]
fn pool_exhaustion_after_growth_preserves_previously_accepted_coverage() {
    let extent = [512, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    r.stamp.pools[StorageMode::Scalar.index()] = Some(BlockPool::with_max_slots(
        &r.device,
        &r.raster_tiers.paint,
        StorageMode::Scalar,
        64,
    ));
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let mut fill64 = Vec::new();
    for sy in 0..8u32 {
        for sx in 0..8u32 {
            fill64.push(make_dab(
                [sx as f32 * 64.0 + 32.0, sy as f32 * 64.0 + 32.0],
                8.0,
                [0.9, 0.2, 0.1, 1.0],
                1.0,
                1.0,
            ));
        }
    }
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &fill64,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, fill64.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    let before = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32);
    assert!((before[0] - 0.9).abs() < 1e-2 && (before[3] - 1.0).abs() < 1e-2);

    let saved_limit = r.raster_tiers.raster.limit();
    let used = r.raster_tiers.raster.used();
    r.raster_tiers.raster.set_limit(used, 0);

    let overflow = [
        make_dab([32.0, 8.0 * 64.0 + 32.0], 8.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([96.0, 8.0 * 64.0 + 32.0], 8.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([160.0, 8.0 * 64.0 + 32.0], 8.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([224.0, 8.0 * 64.0 + 32.0], 8.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0),
    ];
    let err = submit_ready(
        &mut r,
        FramePacket {
            dabs: &overflow,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 4, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(matches!(err, Err(GpuRasterError::StrokeMemory)));
    let _ = r.take_refused_stroke();
    r.raster_tiers.raster.set_limit(saved_limit, 0);
    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    let after_refusal = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32);
    assert_eq!(after_refusal, before);

    let grow_two = [overflow[0], overflow[1]];
    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &grow_two,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 2, style, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    let after_discard = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32);
    assert_eq!(after_discard, before);
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().block_count(), 1);
}

#[test]
fn undo_during_pending_gpu_merge_cancels_immediately_and_redo_restores_exact_pixels() {
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};

    let extent = [2048u32, 2048];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let make_doc = || {
        let mut doc = doc_with_color(extent, color);
        let owner = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(owner);
        doc.working.target = Some(tid);
        doc
    };
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 420.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    let events: Vec<PenEvent> = (0..=16)
        .map(|i| {
            let t = i as f32 / 16.0;
            let phase = if i == 0 {
                PenPhase::Down
            } else if i == 16 {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            PenEvent {
                device_id: 1,
                sequence: i as u64 + 1,
                timestamp_ns: (i as u64 + 1) * 8_000_000,
                view_revision: 0,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point {
                    x: 120.0 + 1800.0 * t,
                    y: 120.0 + 1800.0 * t,
                },
                pressure: if phase == PenPhase::Up { 0.0 } else { 0.85 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            }
        })
        .collect();

    let run = |undo_and_redo: bool| {
        let doc = make_doc();
        let view = crate::test_support::view(extent);
        let (mut input, consumer) = input_queue(64);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut engine = CanvasEngine::new(
            r,
            doc,
            consumer,
            view,
            ViewTransform { revision: 0, surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
        )
        .unwrap();
        engine.set_brush(brush.clone()).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
            let deadline = Instant::now() + Duration::from_secs(15);
            while engine.backend().artwork_frame.is_none()
                || engine.has_pending_document_edits()
                || engine.backend().stamp.merge_pending()
            {
                assert!(Instant::now() < deadline);
                engine.render_frame().unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
        };
        settle(&mut engine);
        let blank = canonical_pixels(engine.backend_mut());

        for &ev in &events {
            input.push(ev).unwrap();
            let deadline = Instant::now() + Duration::from_secs(15);
            loop {
                engine.render_frame_at(ev.timestamp_ns).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                if !engine.has_pending_input() {
                    break;
                }
                assert!(Instant::now() < deadline);
            }
        }
        assert_eq!(engine.metrics().committed_strokes, 1);
        if undo_and_redo {
            assert!(engine.backend().stamp.merge_pending());
            settle(&mut engine);
            assert!(engine.undo().unwrap());
            assert!(engine.can_redo());
            settle(&mut engine);
            assert_eq!(canonical_pixels(engine.backend_mut()), blank);
            assert!(engine.redo().unwrap());
        }
        settle(&mut engine);
        canonical_pixels(engine.backend_mut())
    };

    let expected = run(false);
    let actual = run(true);
    assert_eq!(actual, expected);
}

#[test]
fn very_low_flow_accumulates_on_paint_erase_and_mask() {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let low_flow = 1e-6_f32;
    let dabs = vec![make_dab([32.0, 32.0], 16.0, [1.0, 1.0, 1.0, 1.0], low_flow, 1.0); 200];

    let paint_doc = doc_with_color(extent, color);
    let ptid = target(&paint_doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let paint_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    for step in 0..4u32 {
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &dabs[step as usize * 50..(step as usize + 1) * 50],
                dab_batches: &[make_batch(ptid, 1, DabBatchKind::Persistent, step == 0, step == 3, 0, 50, paint_style.clone(), extent)],
                ..packet(paint_doc.scene(), extent)
            },
        )
        .unwrap();
    }
    submit_settled(&mut r, packet(paint_doc.scene(), extent));
    let painted = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32);
    assert!(painted[3] > 1.5e-4 && painted[3] < 2.5e-4, "paint low flow: {painted:?}");

    let fill = make_dab([32.0, 32.0], 32.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[fill],
            dab_batches: &[make_batch(ptid, 2, DabBatchKind::Persistent, true, true, 0, 1, paint_style.clone(), extent)],
            ..packet(paint_doc.scene(), extent)
        },
    );
    let mut erase_style = paint_style.clone();
    erase_style.mode = DabMode::Erase;
    for step in 0..4u32 {
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &dabs[step as usize * 50..(step as usize + 1) * 50],
                dab_batches: &[make_batch(ptid, 3, DabBatchKind::Persistent, step == 0, step == 3, 0, 50, erase_style.clone(), extent)],
                ..packet(paint_doc.scene(), extent)
            },
        )
        .unwrap();
    }
    submit_settled(&mut r, packet(paint_doc.scene(), extent));
    let erased = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32);
    let erased_delta = 1.0 - erased[3];
    assert!(erased_delta > 1.5e-4 && erased_delta < 2.5e-4, "erase low flow: {erased:?}");

    let mut mask_doc = doc_with_color(extent, color);
    let paint_tid = target(&mask_doc);
    let mut mask = reveal_all(extent, [0, 0]);
    mask.source.default_coverage = 0.0;
    set_mask(&mut mask_doc, mask);
    let mask_tid = SourceTarget::Coverage(mask_snapshot(&mask_doc).target);
    let mut rm = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(
        &mut rm,
        FramePacket {
            dabs: &[fill],
            dab_batches: &[make_batch(paint_tid, 1, DabBatchKind::Persistent, true, true, 0, 1, paint_style.clone(), extent)],
            ..packet(mask_doc.scene(), extent)
        },
    );
    for step in 0..4u32 {
        submit_ready(
            &mut rm,
            FramePacket {
                dabs: &dabs[step as usize * 50..(step as usize + 1) * 50],
                dab_batches: &[make_batch(mask_tid, 2, DabBatchKind::Persistent, step == 0, step == 3, 0, 50, paint_style.clone(), extent)],
                ..packet(mask_doc.scene(), extent)
            },
        )
        .unwrap();
    }
    submit_settled(&mut rm, packet(mask_doc.scene(), extent));
    let masked = pixel_at(&canonical_pixels(&mut rm), extent[0], 32, 32);
    assert!(masked[3] > 1.5e-4 && masked[3] < 2.5e-4, "mask low flow: {masked:?}");
}

#[test]
fn tiny_mapped_grain_depth_above_zero_base_is_not_omitted() {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let grain_id = AssetId::from("test:stamp-tiny-grain-zero");
    let grain_bytes = vec![0u8; 64];
    r.prepare_asset(
        &grain_id,
        HostImage {
            width: 8,
            height: 8,
            stride: 8,
            format: PixelFormat::R8Unorm,
            bytes: &grain_bytes,
        },
    )
    .unwrap();
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.grain = Some(layer_core::BrushGrain {
        depth: 0.0,
        texture: Some(grain_id),
        placement: GrainPlacement::CanvasFixed,
        ..layer_core::BrushGrain::paper(0.0)
    });
    let mut dab_zero = make_dab([32.0, 32.0], 16.0, [1.0, 1.0, 1.0, 1.0], 0.8, 1.0);
    dab_zero.material[0] = 0.0;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab_zero],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let a_zero = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32)[3];

    let mut dab_tiny = dab_zero;
    dab_tiny.material[0] = 5e-5;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab_tiny],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let a_tiny = pixel_at(&canonical_pixels(&mut r), extent[0], 32, 32)[3];
    assert!(a_zero - a_tiny > 1e-5, "tiny mapped grain depth was dropped: zero={a_zero} tiny={a_tiny}");
}

#[test]
fn alpha_threshold_at_one_keeps_smooth_aa_ramp_on_paint_and_mask() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let dab = make_dab([64.0, 64.0], 56.0, [1.0, 1.0, 1.0, 1.0], 1.0, 0.0);
    let count_mid = |px: &[[f32; 4]]| {
        px.iter()
            .filter(|p| p[3] > 0.05 && p[3] < 0.95)
            .count()
    };

    for aa in [true, false] {
        let doc = doc_with_color(extent, color);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.rendering.alpha_threshold = 1.0;
        style.rendering.anti_aliasing = aa;
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[dab],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let mids = count_mid(&canonical_pixels(&mut r));
        if aa {
            assert!(mids > 0, "paint threshold=1.0 with AA must keep intermediate samples");
        } else {
            assert_eq!(mids, 0, "paint threshold=1.0 without AA must stay hard");
        }

        let mut mdoc = doc_with_color(extent, color);
        let ptid = target(&mdoc);
        let mut mask = reveal_all(extent, [0, 0]);
        mask.source.default_coverage = 0.0;
        set_mask(&mut mdoc, mask);
        let mtid = SourceTarget::Coverage(mask_snapshot(&mdoc).target);
        let mut rm = WgpuRasterizer::new_native_headless(color).unwrap();
        let fill = make_dab([64.0, 64.0], 96.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
        submit_settled(
            &mut rm,
            FramePacket {
                dabs: &[fill],
                dab_batches: &[make_batch(ptid, 1, DabBatchKind::Persistent, true, true, 0, 1, stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal), extent)],
                ..packet(mdoc.scene(), extent)
            },
        );
        submit_settled(
            &mut rm,
            FramePacket {
                dabs: &[dab],
                dab_batches: &[make_batch(mtid, 2, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
                ..packet(mdoc.scene(), extent)
            },
        );
        let mask_mids = count_mid(&canonical_pixels(&mut rm));
        if aa {
            assert!(mask_mids > 0, "mask threshold=1.0 with AA must keep intermediate samples");
        } else {
            assert_eq!(mask_mids, 0, "mask threshold=1.0 without AA must stay hard");
        }
    }
}

#[test]
fn promotion_and_same_frame_prediction_pool_exhaustion_rolls_back_cleanly() {
    let extent = [512, 512];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    r.stamp.pools[StorageMode::ColorSdr.index()] = Some(BlockPool::with_max_slots(
        &r.device,
        &r.raster_tiers.paint,
        StorageMode::ColorSdr,
        16,
    ));
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let red = [
        make_dab([32.0, 32.0], 8.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        make_dab([96.0, 32.0], 8.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &red,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
    let before = canonical_pixels(&mut r);
    assert!((pixel_at(&before, extent[0], 32, 32)[0] - 0.9).abs() < 1e-2);

    let saved_limit = r.raster_tiers.raster.limit();
    let used = r.raster_tiers.raster.used();
    r.raster_tiers.raster.set_limit(used, 0);

    let frame2_dabs = [
        make_dab([160.0, 32.0], 8.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
        make_dab([224.0, 32.0], 8.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 8.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
        make_dab([352.0, 32.0], 8.0, [0.1, 0.8, 0.2, 1.0], 1.0, 1.0),
    ];
    let frame2_batches = [
        make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
        make_batch(tid, 1, DabBatchKind::Persistent, false, false, 1, 3, style.clone(), extent),
    ];
    let err = submit_ready(
        &mut r,
        FramePacket {
            dabs: &frame2_dabs,
            dab_batches: &frame2_batches,
            ..packet(doc.scene(), extent)
        },
    );
    assert!(matches!(err, Err(GpuRasterError::StrokeMemory)));
    let _ = r.take_refused_stroke();
    r.raster_tiers.raster.set_limit(saved_limit, 0);
    r.stamp.reclaim_completed();
    let active = r.stamp.active.as_ref().unwrap();
    assert_eq!(active.storage, StorageMode::Scalar);
    assert_eq!(active.committed_slots.len(), 2);
    assert!(active.preview_slots.is_empty());
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().active_slots(), 2);
    assert_eq!(r.stamp.pools[StorageMode::ColorSdr.index()].as_ref().unwrap().active_slots(), 0);

    submit_ready(&mut r, packet(doc.scene(), extent)).unwrap();
    let after = canonical_pixels(&mut r);
    assert_eq!(after, before);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert_eq!(canonical_pixels(&mut r), before);
}

#[test]
fn discarded_preview_frame_does_not_double_free_or_alias_slots() {
    let extent = [512, 256];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let initial = [
        make_dab([32.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([96.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &initial,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    let discarded_dabs = [
        make_dab([160.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([224.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
    ];
    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &discarded_dabs,
            dab_batches: &[
                make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
                make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, style.clone(), extent),
            ],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.active.as_ref().unwrap().committed_slots.len(), 2);
    assert!(r.stamp.active.as_ref().unwrap().preview_slots.is_empty());
    assert_eq!(r.stamp.active_slots(), 2);

    let followup = [
        make_dab([160.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([224.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([288.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
        make_dab([352.0, 32.0], 8.0, [0.8, 0.2, 0.1, 1.0], 1.0, 1.0),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &followup,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 4, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let slots = &r.stamp.active.as_ref().unwrap().committed_slots;
    let unique: std::collections::BTreeSet<SlotRef> = slots.values().copied().collect();
    assert_eq!(slots.len(), 6);
    assert_eq!(unique.len(), 6);
    assert_eq!(r.stamp.active_slots(), 6);

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    for x in [32u32, 96, 160, 224, 288, 352] {
        let c = pixel_at(&px, extent[0], x, 32);
        assert!((c[0] - 0.8).abs() < 1e-2 && (c[3] - 1.0).abs() < 1e-2, "x={x}: {c:?}");
    }
}

#[test]
fn serialized_early_undo_during_gpu_merge_hides_immediately_and_preserves_redo_in_session_capture() {
    use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
    use layer_ui::{CommandId, Platform, PreferenceAction, PreferenceId, PreferenceValue, UiAction, UiSession};

    let extent = [2048u32, 2048];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let make_session = || {
        let mut doc = doc_with_color(extent, color);
        let owner = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(owner);
        doc.working.target = Some(tid);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut session = UiSession::new(r, doc, extent, Platform::Gtk).unwrap();
        session
            .dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::Feedback,
                    value: PreferenceValue::Bool(false),
                },
            })
            .unwrap();
        session
            .dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 })
            .unwrap();
        session
            .dispatch(UiAction::SetBrushSize { value: 420.0 })
            .unwrap();
        session
            .dispatch(UiAction::SetBrushOpacity { value: 1.0 })
            .unwrap();
        session
            .dispatch(UiAction::SetColor { rgba: [0.85, 0.15, 0.15, 1.0] })
            .unwrap();
        session
    };
    let settle_session = |session: &mut UiSession<WgpuRasterizer>, clock: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            *clock += 16_000_000;
            session.frame(*clock, *clock).unwrap();
            session.renderer_mut().wait_idle().unwrap();
            let eng = session.engine();
            if eng.backend().artwork_frame.is_some()
                && !session.holding_input()
                && !eng.has_pending_input()
                && !eng.has_pending_document_edits()
                && !eng.raster_backing_pending()
                && !eng.backend().has_pending_submission()
                && !eng.backend().stamp.merge_pending()
                && !session.defers(&UiAction::Invoke { command: CommandId::Undo })
            {
                break;
            }
            assert!(Instant::now() < deadline);
        }
    };
    let push_stroke = |session: &mut UiSession<WgpuRasterizer>, clock: &mut u64| {
        let [a, b, c, d, x0, y0] = session.camera().document_to_surface();
        let rev = session.camera().revision;
        for i in 0..=16usize {
            let t = i as f32 / 16.0;
            let phase = if i == 0 {
                PenPhase::Down
            } else if i == 16 {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            let px = 120.0 + 1800.0 * t;
            let py = 120.0 + 1800.0 * t;
            *clock += 8_000_000;
            session.pen(PenEvent {
                device_id: 1,
                sequence: i as u64 + 1,
                timestamp_ns: *clock,
                view_revision: rev,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point { x: a * px + c * py + x0, y: b * px + d * py + y0 },
                pressure: if phase == PenPhase::Up { 0.0 } else { 0.85 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            });
            let deadline = Instant::now() + Duration::from_secs(15);
            while session.engine().has_pending_input() {
                session.frame(*clock, *clock).unwrap();
                session.renderer_mut().wait_idle().unwrap();
                assert!(Instant::now() < deadline);
            }
        }
    };

    let mut ref_clock = 10_000_000u64;
    let mut ref_session = make_session();
    settle_session(&mut ref_session, &mut ref_clock);
    let blank_display = ref_session.renderer_mut().readback_srgb_rgba8().unwrap();
    let blank_canonical = canonical_pixels(ref_session.renderer_mut());
    push_stroke(&mut ref_session, &mut ref_clock);
    settle_session(&mut ref_session, &mut ref_clock);
    let expected = canonical_pixels(ref_session.renderer_mut());

    let mut clock = 10_000_000u64;
    let mut session = make_session();
    settle_session(&mut session, &mut clock);
    push_stroke(&mut session, &mut clock);
    assert!(session.renderer_mut().stamp.merge_pending());

    session.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert!(session.command(CommandId::Redo).enabled);
    assert!(!session.recovery_document().busy);
    assert!(session.capture_session().is_ok());

    while session.renderer_mut().stamp.merge_pending() {
        clock += 16_000_000;
        session.frame(clock, clock).unwrap();
        session.renderer_mut().wait_idle().unwrap();
        assert_eq!(session.renderer_mut().readback_srgb_rgba8().unwrap(), blank_display);
    }

    settle_session(&mut session, &mut clock);
    assert_eq!(canonical_pixels(session.renderer_mut()), blank_canonical);
    assert!(session.engine().can_redo());

    let captured = session.capture_session().unwrap();
    let store_path = std::env::temp_dir().join(format!(
        "capy-stamp-early-undo-{}",
        layer_core::PortableId::random()
    ));
    let _ = std::fs::remove_dir_all(&store_path);
    let mut store = pollster::block_on(layer_core::package::session_store::SessionStore::open(&store_path)).unwrap();
    pollster::block_on(captured.checkpoint(&mut store, &std::sync::atomic::AtomicBool::new(false))).unwrap();
    let restored = layer_ui::SessionRestore::from_core(
        pollster::block_on(store.load(
            layer_core::ProjectLimits::default(),
            &std::sync::atomic::AtomicBool::new(false),
        ))
        .unwrap()
        .unwrap(),
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&store_path);
    let mut restored_clock = 10_000_000u64;
    let mut restored_session = UiSession::from_project(
        WgpuRasterizer::new_native_headless(color).unwrap(),
        restored.document().clone(),
        None,
        extent,
        Platform::Gtk,
    )
    .unwrap();
    settle_session(&mut restored_session, &mut restored_clock);
    restored_session.restore_session(restored, true, None).unwrap();
    settle_session(&mut restored_session, &mut restored_clock);
    assert_eq!(canonical_pixels(restored_session.renderer_mut()), blank_canonical);
    assert!(restored_session.engine().can_redo());
    restored_session.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
    settle_session(&mut restored_session, &mut restored_clock);
    assert_eq!(canonical_pixels(restored_session.renderer_mut()), expected);
}

fn navigator_pixels(r: &WgpuRasterizer) -> (crate::display_mips::Plan, Vec<[f32; 4]>) {
    navigator_snapshot_pixels(r).expect("committed navigator root")
}

#[test]
fn large_photo_ellipse_stamp_stroke_presents_live_and_never_truncates() {
    use layer_core::authored::{Occurrence, OccurrenceContent, PaintBase, PaintSource, RecordChange};
    use layer_core::color::source::rgba8_source;
    use layer_core::PortableId;
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [4248u32, 2832];
    let make_photo_doc = |fill_paint_red: bool| {
        let mut doc = paint_document(extent, "Paint");
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = BlendSpace::Perceptual;
        if fill_paint_red {
            let paint_handle = match doc.scene().source_target(doc.scene().order()[0]).unwrap() {
                SourceTarget::Paint(h) => h,
                _ => unreachable!(),
            };
            let red = rgba8_source(extent, |_, _| [210, 30, 30, 255]);
            doc.artwork.paint.get_mut(paint_handle).unwrap().base = Some(PaintBase::new(red.into()));
        }
        let photo = rgba8_source(extent, |x, y| {
            [
                40u8.wrapping_add((x / 17) as u8),
                120u8.wrapping_add((y / 13) as u8),
                200,
                255,
            ]
        });
        let photo_paint = doc
            .artwork
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: extent,
                    raster: Default::default(),
                    base: Some(PaintBase::new(photo.into())),
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let photo_occ = doc
            .artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(photo_paint), "Photo"),
            )
            .unwrap();
        let stack = doc.composition().result;
        doc.artwork.stacks.get_mut(stack).unwrap().entries.push(photo_occ);
        let edit = layer_core::Edit::Stack(RecordChange {
            handle: stack,
            id: doc.artwork.stacks.id(stack).unwrap(),
            value: doc.artwork.stacks.get(stack).cloned(),
        });
        doc.apply(edit).unwrap();
        let working = doc.scene().order()[0];
        let tid = doc.scene().source_target(working).unwrap();
        doc.working.occurrence = Some(working);
        doc.working.target = Some(tid);
        doc
    };

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || !engine.backend().display_published()
            || engine.backend().navigator.pending()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let sample_plan = |buf: &[[f32; 4]], plan: crate::display_mips::Plan, doc_x: u32, doc_y: u32| -> [f32; 4] {
        let tx = (doc_x >> plan.level).min(plan.size[0] - 1);
        let ty = (doc_y >> plan.level).min(plan.size[1] - 1);
        buf[(ty * plan.size[0] + tx) as usize]
    };

    let run_ellipse = |engine: &mut CanvasEngine<WgpuRasterizer>,
                       input: &mut layer_engine::InputProducer<PenEvent>,
                       zoom: f32,
                       steps: usize,
                       seq: &mut u64,
                       ts: &mut u64|
     -> usize {
        let cx = 2124.0f32 * zoom;
        let cy = 1416.0f32 * zoom;
        let rx = 1502.0f32 * zoom;
        let ry = 727.0f32 * zoom;
        let mut rev_increments = 0usize;
        for step in 0..=steps {
            let angle = std::f32::consts::TAU * (step as f32 / steps as f32);
            let phase = if step == 0 {
                PenPhase::Down
            } else if step == steps {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            let ev = PenEvent {
                device_id: 1,
                sequence: *seq,
                timestamp_ns: *ts,
                view_revision: 0,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point {
                    x: cx + rx * angle.cos(),
                    y: cy + ry * angle.sin(),
                },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            };
            *seq += 1;
            *ts += 8_000_000;
            input.push(ev).unwrap();
            let rev_before = engine.backend().composite_revision;
            let deadline = Instant::now() + Duration::from_secs(15);
            while engine.has_pending_input() {
                engine.render_frame_at(ev.timestamp_ns).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                assert!(Instant::now() < deadline);
            }
            if engine.backend().composite_revision == rev_before {
                crate::test_support::land_decodes(engine.backend());
                engine.render_frame_at(ev.timestamp_ns).unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
            if step < steps && engine.backend().composite_revision != rev_before {
                rev_increments += 1;
            }
        }
        rev_increments
    };

    let quadrants = [
        ("right", 3626u32, 1416u32),
        ("left", 622u32, 1416u32),
        ("top", 2124u32, 689u32),
        ("bottom", 2124u32, 2143u32),
    ];

    for (zoom, expected_level) in [(0.2064f32, 2u32), (0.464f32, 1u32)] {
        let inv_zoom = 1.0 / zoom;
        let mut fit_view = crate::test_support::view([
            (extent[0] as f32 * zoom).round() as u32,
            (extent[1] as f32 * zoom).round() as u32,
        ]);
        fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
        let view_xform = ViewTransform {
            revision: 0,
            surface_to_document: [inv_zoom, 0.0, 0.0, inv_zoom, 0.0, 0.0],
        };

        let doc = make_photo_doc(false);
        let (mut input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 1024.0;
        brush.color_rgba_linear = [0.02, 0.02, 0.02, 1.0];
        engine.set_brush(brush).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: true,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        settle(&mut engine);
        assert_eq!(engine.backend().scale_display.as_ref().unwrap().plan.level, expected_level as i32);

        let mut seq = 1u64;
        let mut ts = 10_000_000u64;
        let _ = run_ellipse(&mut engine, &mut input, zoom, 20, &mut seq, &mut ts);
        settle(&mut engine);
        assert!(engine.undo().unwrap());
        settle(&mut engine);

        let steps = 40usize;
        let rev_increments = run_ellipse(&mut engine, &mut input, zoom, steps, &mut seq, &mut ts);
        assert_eq!(engine.metrics().stroke_memory_refusals, 0, "zoom={zoom}: no StrokeMemory refusal");
        assert!(
            rev_increments >= steps - 4,
            "zoom={zoom}: live stroke must present every frame: {rev_increments}/{steps}"
        );

        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
        let disp_at_commit = crate::scene::scale::tests::display_pixels(engine.backend());
        let plan = engine.backend().scale_display.as_ref().unwrap().plan;
        for (label, x, y) in quadrants {
            let px = sample_plan(&disp_at_commit, plan, x, y);
            assert!(
                px[2] < 0.35,
                "zoom={zoom} Paintbrush AT COMMIT {label} must be dark, got {px:?}"
            );
        }

        settle(&mut engine);
        let disp = crate::scene::scale::tests::display_pixels(engine.backend());
        let (nav_plan, nav) = navigator_pixels(engine.backend());
        let canon = canonical_pixels(engine.backend_mut());
        for (label, x, y) in quadrants {
            let d = sample_plan(&disp, plan, x, y);
            let n = sample_plan(&nav, nav_plan, x, y);
            let c = pixel_at(&canon, extent[0], x, y);
            assert!(d[2] < 0.35, "zoom={zoom} Paintbrush settled disp {label}: {d:?}");
            assert!(n[2] < 0.35, "zoom={zoom} Paintbrush settled nav {label}: {n:?}");
            assert!(c[2] < 0.15, "zoom={zoom} Paintbrush canonical {label}: {c:?}");
        }
    }

    let zoom = 0.2064f32;
    let inv_zoom = 1.0 / zoom;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [inv_zoom, 0.0, 0.0, inv_zoom, 0.0, 0.0],
    };

    {
        let doc = make_photo_doc(true);
        let (mut input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
        let mut eraser = stamp_brush(DefaultBrushPreset::Eraser);
        eraser.diameter = 1024.0;
        engine.set_brush(eraser).unwrap();
        engine.set_tool(layer_core::StrokeTool::Eraser);
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: true,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        settle(&mut engine);
        let mut seq = 1u64;
        let mut ts = 10_000_000u64;
        let _ = run_ellipse(&mut engine, &mut input, zoom, 20, &mut seq, &mut ts);
        settle(&mut engine);
        assert!(engine.undo().unwrap());
        settle(&mut engine);
        let steps = 40usize;
        let rev_increments = run_ellipse(&mut engine, &mut input, zoom, steps, &mut seq, &mut ts);
        assert_eq!(engine.metrics().stroke_memory_refusals, 0);
        assert!(rev_increments >= steps - 4, "Eraser live updates: {rev_increments}/{steps}");
        settle(&mut engine);
        let disp = crate::scene::scale::tests::display_pixels(engine.backend());
        let plan = engine.backend().scale_display.as_ref().unwrap().plan;
        let (nav_plan, nav) = navigator_pixels(engine.backend());
        for (label, x, y) in quadrants {
            let d = sample_plan(&disp, plan, x, y);
            let n = sample_plan(&nav, nav_plan, x, y);
            assert!(d[2] > 0.60, "Eraser 1024 disp {label} must reveal blue photo, got {d:?}");
            assert!(n[2] > 0.60, "Eraser 1024 nav {label} must reveal blue photo, got {n:?}");
        }
    }

    {
        let doc = make_photo_doc(false);
        let (mut input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
        let mut glaze = default_brush(DefaultBrushPreset::MultiplyGlaze);
        glaze.diameter = 1024.0;
        glaze.color_rgba_linear = [0.22, 0.22, 0.22, 1.0];
        engine.set_brush(glaze).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: true,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        settle(&mut engine);
        let mut seq = 1u64;
        let mut ts = 10_000_000u64;
        let _ = run_ellipse(&mut engine, &mut input, zoom, 20, &mut seq, &mut ts);
        settle(&mut engine);
        assert!(engine.undo().unwrap());
        settle(&mut engine);
        let steps = 40usize;
        let rev_increments = run_ellipse(&mut engine, &mut input, zoom, steps, &mut seq, &mut ts);
        assert_eq!(engine.metrics().stroke_memory_refusals, 0);
        assert!(rev_increments >= steps - 4, "MultiplyGlaze live updates: {rev_increments}/{steps}");
        settle(&mut engine);
        let disp = crate::scene::scale::tests::display_pixels(engine.backend());
        let plan = engine.backend().scale_display.as_ref().unwrap().plan;
        let (nav_plan, nav) = navigator_pixels(engine.backend());
        let canon = canonical_pixels(engine.backend_mut());
        for (label, x, y) in quadrants {
            let d = sample_plan(&disp, plan, x, y);
            let n = sample_plan(&nav, nav_plan, x, y);
            let c = pixel_at(&canon, extent[0], x, y);
            assert!(d[2] < 0.38, "MultiplyGlaze 1024 disp {label} must darken strongly, got {d:?}");
            assert!(n[2] < 0.38, "MultiplyGlaze 1024 nav {label} must darken strongly, got {n:?}");
            assert!(c[2] < 0.12, "MultiplyGlaze 1024 canonical {label} must darken below brush color, got {c:?}");
        }
    }

    {
        let doc = make_photo_doc(false);
        let (mut input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
        let mut spray = default_brush(DefaultBrushPreset::Spray);
        spray.diameter = 256.0;
        spray.color_rgba_linear = [0.02, 0.02, 0.02, 1.0];
        engine.set_brush(spray).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: true,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        settle(&mut engine);
        let disp_before = crate::scene::scale::tests::display_pixels(engine.backend());
        let mut seq = 1u64;
        let mut ts = 10_000_000u64;
        let _ = run_ellipse(&mut engine, &mut input, zoom, 20, &mut seq, &mut ts);
        settle(&mut engine);
        assert!(engine.undo().unwrap());
        settle(&mut engine);
        let steps = 40usize;
        let rev_increments = run_ellipse(&mut engine, &mut input, zoom, steps, &mut seq, &mut ts);
        assert_eq!(engine.metrics().stroke_memory_refusals, 0);
        assert!(rev_increments >= steps - 4, "Spray 256 live updates: {rev_increments}/{steps}");
        settle(&mut engine);
        let disp_after = crate::scene::scale::tests::display_pixels(engine.backend());
        let plan = engine.backend().scale_display.as_ref().unwrap().plan;
        for (label, cx, cy) in quadrants {
            let mut changed = 0usize;
            for dy in (-160i32..=160).step_by(16) {
                for dx in (-160i32..=160).step_by(16) {
                    let x = (cx as i32 + dx).clamp(0, extent[0] as i32 - 1) as u32;
                    let y = (cy as i32 + dy).clamp(0, extent[1] as i32 - 1) as u32;
                    let b = sample_plan(&disp_before, plan, x, y);
                    let a = sample_plan(&disp_after, plan, x, y);
                    if (b[2] - a[2]).abs() > 0.05 {
                        changed += 1;
                    }
                }
            }
            assert!(changed > 0, "Spray 256 disp {label} band must contain painted particles");
        }
    }
}

#[test]
fn multiply_glaze_overlapping_dabs_darken_per_dab_like_reference() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let encode_srgb = |c: f32| RgbSpace::Srgb.encode(f64::from(c)) as f32;
    let decode_srgb = |c: f32| RgbSpace::Srgb.decode(f64::from(c)) as f32;
    let mul_step = |src: [f32; 4], dst: [f32; 4]| -> [f32; 4] {
        if src[3] == 0.0 {
            return dst;
        }
        if dst[3] == 0.0 {
            return src;
        }
        let s_rgb = [src[0] / src[3], src[1] / src[3], src[2] / src[3]];
        let d_rgb = [dst[0] / dst[3], dst[1] / dst[3], dst[2] / dst[3]];
        let a = src[3] + dst[3] * (1.0 - src[3]);
        [
            (1.0 - src[3]) * dst[0] + (1.0 - dst[3]) * src[0] + src[3] * dst[3] * (s_rgb[0] * d_rgb[0]),
            (1.0 - src[3]) * dst[1] + (1.0 - dst[3]) * src[1] + src[3] * dst[3] * (s_rgb[1] * d_rgb[1]),
            (1.0 - src[3]) * dst[2] + (1.0 - dst[3]) * src[2] + src[3] * dst[3] * (s_rgb[2] * d_rgb[2]),
            a,
        ]
    };

    for blend_space in [BlendSpace::Perceptual, BlendSpace::Linear] {
        for diameter in [30.0f32, 256.0, 1024.0] {
            let side = if diameter >= 512.0 { 1280u32 } else { 384u32 };
            let extent = [side, side];
            let center = side as f32 * 0.5;
            let mut doc = doc_with_color(extent, color);
            doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = blend_space;
            let tid = target(&doc);
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            let style = stamp_style(
                BrushAccumulation::Flow,
                1.0,
                blend_space,
                BrushBlendMode::Multiply,
            );
            let dab_rgb_lin = [0.22f32, 0.22, 0.22];
            let flow = 0.22f32;
            let n = 16usize;
            let dabs = vec![
                make_dab(
                    [center, center],
                    diameter * 0.5,
                    [dab_rgb_lin[0], dab_rgb_lin[1], dab_rgb_lin[2], 1.0],
                    flow,
                    1.0,
                );
                n
            ];

            submit_ready(
                &mut r,
                FramePacket {
                    blend_space,
                    dabs: &dabs[..1],
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            let one_dab_live = pixel_at(&canonical_pixels(&mut r), side, side / 2, side / 2);

            submit_ready(
                &mut r,
                FramePacket {
                    blend_space,
                    dabs: &dabs[1..],
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, (n - 1) as u32, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            let multi_live = pixel_at(&canonical_pixels(&mut r), side, side / 2, side / 2);

            submit_settled(
                &mut r,
                FramePacket {
                    blend_space,
                    dabs: &[],
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            );
            let multi_merged = pixel_at(&canonical_pixels(&mut r), side, side / 2, side / 2);

            let dab_enc = if blend_space == BlendSpace::Perceptual {
                encode_srgb(dab_rgb_lin[0])
            } else {
                dab_rgb_lin[0]
            };
            let mut state = [0.0f32; 4];
            for _ in 0..n {
                state = mul_step([dab_enc * flow, dab_enc * flow, dab_enc * flow, flow], state);
            }
            let expected_rgb = if blend_space == BlendSpace::Perceptual {
                decode_srgb(state[0] / state[3]) * state[3]
            } else {
                state[0]
            };
            let expected_a = state[3];
            assert!(
                (multi_merged[0] - expected_rgb).abs() < 2e-3 && (multi_merged[3] - expected_a).abs() < 2e-3,
                "{blend_space:?} d={diameter}: got {multi_merged:?}, expected rgb={expected_rgb} a={expected_a}"
            );
            assert!(
                multi_merged[0] / multi_merged[3] < (one_dab_live[0] / one_dab_live[3]) * 0.35,
                "{blend_space:?} d={diameter}: overlapping Multiply Glaze must darken strongly (1-dab={one_dab_live:?}, {n}-dab={multi_merged:?})"
            );
            for c in 0..4 {
                assert!(
                    (multi_live[c] - multi_merged[c]).abs() < 1e-4,
                    "{blend_space:?} d={diameter}: live vs merged mismatch: {multi_live:?} vs {multi_merged:?}"
                );
            }
        }
    }

    let extent = [256u32, 256];
    let mut doc = doc_with_color(extent, color);
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = BlendSpace::Perceptual;
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let normal = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Perceptual, BrushBlendMode::Normal);
    let base_dab = make_dab([128.0, 128.0], 120.0, [0.75, 0.65, 0.55, 1.0], 1.0, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &[base_dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, normal, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let glaze = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Perceptual, BrushBlendMode::Multiply);
    let glaze_dabs = vec![make_dab([128.0, 128.0], 64.0, [0.22, 0.22, 0.22, 1.0], 0.22, 1.0); 12];
    submit_settled(
        &mut r,
        FramePacket {
            blend_space: BlendSpace::Perceptual,
            dabs: &glaze_dabs,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, glaze_dabs.len() as u32, glaze, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let actual = pixel_at(&canonical_pixels(&mut r), 256, 128, 128);
    let mut state = [encode_srgb(0.75), encode_srgb(0.65), encode_srgb(0.55), 1.0];
    let c_enc = encode_srgb(0.22);
    for _ in 0..12 {
        state = mul_step([c_enc * 0.22, c_enc * 0.22, c_enc * 0.22, 0.22], state);
    }
    let expected = [decode_srgb(state[0]), decode_srgb(state[1]), decode_srgb(state[2]), 1.0];
    for c in 0..4 {
        assert!(
            (actual[c] - expected[c]).abs() < 2e-3,
            "painted base channel {c}: actual={actual:?} expected={expected:?}"
        );
    }
}

#[test]
fn a_finishing_stroke_makes_its_next_pages_before_the_card_is_done_with_the_last_ones() {
    let extent = [3072u32, 1536];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let style = stamp_style(BrushAccumulation::Flow, 0.9, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs: Vec<Dab> = (0..72)
        .map(|i| {
            let center = [128.0 + (i % 12) as f32 * 256.0, 128.0 + (i / 12) as f32 * 256.0];
            make_dab(center, 48.0, [0.2, 0.7, 0.4, 1.0], 0.85, 0.9)
        })
        .collect();
    let batch = |start, end, count| make_batch(tid, 1, DabBatchKind::Persistent, start, end, 0, count, style.clone(), extent);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let live = FramePacket { dabs: &dabs, dab_batches: &[batch(true, false, 72)], ..packet(doc.scene(), extent) };
    submit_ready(&mut r, live).unwrap();
    complete(&r);
    submit_ready(&mut r, FramePacket { dabs: &[], dab_batches: &[batch(false, true, 0)], ..packet(doc.scene(), extent) }).unwrap();

    let ahead = |r: &WgpuRasterizer| {
        let m = r.stamp.merging.as_ref().unwrap();
        (m.destinations.len(), m.spare_destinations.iter().filter(|spare| spare.fresh).count(), m.spare_destinations.len())
    };
    assert_eq!(ahead(&r), (16, 56, 56), "pages of the next step are ready while the first one is on the card");
    let prepared: Vec<_> =
        r.stamp.merging.as_ref().unwrap().spare_destinations.iter().map(|spare| spare.surface.texture()).collect();

    let step = |r: &mut WgpuRasterizer| {
        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        assert!(r.step_stamp_merge(&mut encoder).unwrap());
        encoder
    };
    let dropped = step(&mut r);
    assert_eq!(ahead(&r), (32, 40, 40), "a step uses the pages that are ready");
    drop(dropped);
    r.reconcile_stamp_frame();
    assert_eq!(ahead(&r), (16, 40, 56), "a dropped step gives its pages back as written ones");

    let sent = step(&mut r);
    r.uploads.finish(&sent);
    sent.submit(&r.queue);
    r.reconcile_stamp_frame();
    assert_eq!(ahead(&r), (32, 40, 40), "only as many pages as the stroke still needs");
    assert!(
        r.stamp.merging.as_ref().unwrap().destinations[16..].iter().all(|d| prepared.contains(&d.surface.texture())),
        "a step creates no pages of its own"
    );
}
#[test]
fn discarded_stamp_pen_up_and_merge_chunk_preserve_all_pages() {
    let extent = [3072u32, 1536];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let style = stamp_style(BrushAccumulation::Flow, 0.9, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs: Vec<Dab> = (0..6)
        .flat_map(|row| {
            (0..12).map(move |col| {
                let idx = row * 12 + col;
                make_dab(
                    [128.0 + col as f32 * 256.0, 128.0 + row as f32 * 256.0],
                    48.0,
                    [
                        0.1 + 0.01 * idx as f32,
                        0.85 - 0.008 * idx as f32,
                        0.15 + 0.005 * row as f32,
                        1.0,
                    ],
                    0.85,
                    0.9,
                )
            })
        })
        .collect();
    let dab_count = dabs.len() as u32;

    let mut r_ref = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(
        &mut r_ref,
        FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dab_count, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let expected = canonical_pixels(&mut r_ref);

    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dab_count, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);

    r.test.discard_frame = true;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(!r.stamp.merge_pending());
    assert!(r.stamp.active.is_some());
    assert!(!r.has_pending_submission());

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    complete(&r);
    assert!(r.stamp.merge_pending());
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, MERGE_CHUNK_PAGES);

    let mut dropped_mid = submission::CommandEncoder::new(
        &r.device,
        &wgpu::CommandEncoderDescriptor { label: Some("discarded mid merge chunk") },
    );
    assert!(r.step_stamp_merge(&mut dropped_mid).unwrap());
    drop(dropped_mid);
    r.reconcile_stamp_frame();
    assert!(r.stamp.merge_pending());
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, MERGE_CHUNK_PAGES);

    let mut chunk2 = submission::CommandEncoder::new(
        &r.device,
        &wgpu::CommandEncoderDescriptor { label: Some("merge chunk 2") },
    );
    assert!(r.step_stamp_merge(&mut chunk2).unwrap());
    r.uploads.finish(&chunk2);
    chunk2.submit(&r.queue);
    complete(&r);
    r.reconcile_stamp_frame();
    assert!(r.stamp.merge_pending());
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, MERGE_CHUNK_PAGES * 2);

    while r.stamp.merging.as_ref().unwrap().pages.len() - r.stamp.merging.as_ref().unwrap().next_page > MERGE_CHUNK_PAGES {
        let mut mid = submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("merge intermediate chunk") },
        );
        assert!(r.step_stamp_merge(&mut mid).unwrap());
        r.uploads.finish(&mid);
        mid.submit(&r.queue);
        complete(&r);
        r.reconcile_stamp_frame();
        assert!(r.stamp.merge_pending());
    }

    let mut dropped_final = submission::CommandEncoder::new(
        &r.device,
        &wgpu::CommandEncoderDescriptor { label: Some("discarded final merge chunk") },
    );
    assert!(r.step_stamp_merge(&mut dropped_final).unwrap());
    assert!(!r.stamp.merge_pending());
    drop(dropped_final);
    r.reconcile_stamp_frame();
    assert!(r.stamp.merge_pending());

    submit_settled(&mut r, packet(doc.scene(), extent));
    assert!(!r.stamp.merge_pending());
    let layer = r.paint_layers.iter().find(|l| l.id == tid).unwrap();
    assert!(layer.pages.len() > MERGE_CHUNK_PAGES * 2);
    assert!(
        layer.pages.iter().all(|p| p.secondary.is_none() && !p.active_secondary),
        "empty-layer stamp merge must not allocate companion surfaces even after discarded chunks"
    );
    let actual = canonical_pixels(&mut r);
    assert_eq!(actual, expected);

    let small_extent = [512u32, 256];
    let small_doc = doc_with_color(small_extent, color);
    let small_tid = target(&small_doc);
    let small_dabs = [dabs[0], dabs[1]];
    let mut r_small_ref = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(
        &mut r_small_ref,
        FramePacket {
            dabs: &small_dabs,
            dab_batches: &[make_batch(small_tid, 1, DabBatchKind::Persistent, true, true, 0, 2, style.clone(), small_extent)],
            ..packet(small_doc.scene(), small_extent)
        },
    );
    let expected_small = canonical_pixels(&mut r_small_ref);

    let mut r_small = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_ready(
        &mut r_small,
        FramePacket {
            dabs: &small_dabs,
            dab_batches: &[make_batch(small_tid, 1, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), small_extent)],
            ..packet(small_doc.scene(), small_extent)
        },
    )
    .unwrap();
    complete(&r_small);
    r_small.test.discard_frame = true;
    submit_ready(
        &mut r_small,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(small_tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), small_extent)],
            ..packet(small_doc.scene(), small_extent)
        },
    )
    .unwrap();
    assert!(!r_small.stamp.merge_pending());
    assert!(r_small.stamp.active.is_some());
    submit_settled(
        &mut r_small,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(small_tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, small_extent)],
            ..packet(small_doc.scene(), small_extent)
        },
    );
    assert_eq!(canonical_pixels(&mut r_small), expected_small);

    let cold_extent = [4608u32, 256];
    let cold_color = DocumentColor::default();
    let mut cold_doc = doc_with_color(cold_extent, cold_color);
    let cold_tid = target(&cold_doc);
    let cold_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let bg_dabs: Vec<Dab> = (0..18).map(|i| {
        let col = if i % 2 == 0 { [0.1, 0.85, 0.2, 1.0] } else { [0.1, 0.2, 0.9, 1.0] };
        make_dab([128.0 + i as f32 * 256.0, 128.0], 48.0, col, 1.0, 1.0)
    }).collect();
    let fg_dabs: Vec<Dab> = (0..18).map(|i| {
        make_dab([128.0 + i as f32 * 256.0, 128.0], 40.0, [0.9, 0.1, 0.1, 0.45], 0.45, 1.0)
    }).collect();
    let mut r_seed = WgpuRasterizer::new_native_headless(cold_color).unwrap();
    let bg_rev = layer_core::raster::RasterRevision::pending();
    submit_settled(&mut r_seed, FramePacket {
        reset_layers: true, dabs: &bg_dabs,
        dab_batches: &[make_batch(cold_tid, 1, DabBatchKind::Persistent, true, true, 0, 18, cold_style.clone(), cold_extent)],
        stamp_publication: Some((cold_tid, &bg_rev)),
        ..packet(cold_doc.scene(), cold_extent)
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while !bg_rev.host_backed() { assert!(Instant::now() < deadline); std::thread::sleep(Duration::from_millis(1)); }
    paint_mut(&mut cold_doc).raster = bg_rev;

    let mut r_cold_ref = WgpuRasterizer::new_native_headless(cold_color).unwrap();
    let ref_pub = layer_core::raster::RasterRevision::pending();
    submit_settled(&mut r_cold_ref, FramePacket { reset_layers: true, ..packet(cold_doc.scene(), cold_extent) });
    submit_settled(&mut r_cold_ref, FramePacket {
        dabs: &fg_dabs,
        dab_batches: &[make_batch(cold_tid, 2, DabBatchKind::Persistent, true, true, 0, 18, cold_style.clone(), cold_extent)],
        stamp_publication: Some((cold_tid, &ref_pub)),
        ..packet(cold_doc.scene(), cold_extent)
    });
    while !ref_pub.host_backed() { assert!(Instant::now() < deadline); std::thread::sleep(Duration::from_millis(1)); }

    let mut r_cold = WgpuRasterizer::new_native_headless(cold_color).unwrap();
    let cold_view = packet(cold_doc.scene(), cold_extent).view;
    submit_settled(&mut r_cold, FramePacket { reset_layers: true, ..packet(cold_doc.scene(), cold_extent) });
    submit_ready(&mut r_cold, FramePacket {
        dabs: &fg_dabs,
        dab_batches: &[make_batch(cold_tid, 2, DabBatchKind::Persistent, true, false, 0, 18, cold_style.clone(), cold_extent)],
        ..packet(cold_doc.scene(), cold_extent)
    }).unwrap();
    complete(&r_cold);
    let cold_pub = layer_core::raster::RasterRevision::pending();
    submit_ready(&mut r_cold, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(cold_tid, 2, DabBatchKind::Persistent, false, true, 0, 0, cold_style, cold_extent)],
        stamp_publication: Some((cold_tid, &cold_pub)),
        ..packet(cold_doc.scene(), cold_extent)
    }).unwrap();
    complete(&r_cold);
    assert_eq!(r_cold.stamp.merging.as_ref().unwrap().next_page, MERGE_CHUNK_PAGES);
    r_cold.paint_layers.iter_mut().find(|l| l.id == cold_tid).unwrap().pages.retain(|p| p.coordinate[0] < 16);
    r_cold.source_tiles = std::cell::RefCell::new(crate::scene::sources::DecodedTiles::within(&r_cold.scene_tiers.display, cold_color.space));
    r_cold.memory.invalidate_limits();
    r_cold.refresh_memory_limits();
    let upload_limit = r_cold.source_tiles.borrow().upload_limit();
    let hold_uploads = r_cold.reserve_upload(residency::Class::Authored, upload_limit - crate::scene::sources::NORMALIZED_PAGE_BYTES).unwrap();
    loop {
        assert!(Instant::now() < deadline, "partial upload discard setup did not reach MergeWait::Upload");
        let mut enc = submission::CommandEncoder::new(&r_cold.device, &wgpu::CommandEncoderDescriptor { label: Some("partial cold upload") });
        match r_cold.step_stamp_merge(&mut enc) {
            Ok(true) if r_cold.stamp.merging.as_ref().is_some_and(|m| matches!(m.wait, MergeWait::Upload)) => {
                assert!(enc.has_work(), "first cold input must have uploaded into the discarded encoder");
                assert_eq!(r_cold.stamp.merging.as_ref().unwrap().next_page, MERGE_CHUNK_PAGES);
                drop(enc);
                r_cold.reconcile_stamp_frame();
                break;
            }
            Err(err) if err.is_preparation_pending() => {
                drop(enc);
                r_cold.reconcile_stamp_frame();
                std::thread::sleep(Duration::from_millis(1));
            }
            other => panic!("unexpected step result before partial upload discard: {other:?}"),
        }
    }
    drop(hold_uploads);
    while r_cold.stamp.merge_pending() || r_cold.has_pending_submission() {
        assert!(Instant::now() < deadline, "cold merge after partial upload discard did not finish");
        complete(&r_cold);
        r_cold.poll_pending(cold_view).unwrap();
    }
    while !cold_pub.host_backed() { assert!(Instant::now() < deadline); std::thread::sleep(Duration::from_millis(1)); }
    let (ref_data, got_data) = (ref_pub.try_data().unwrap().unwrap(), cold_pub.try_data().unwrap().unwrap());
    for col in [16u32, 17] {
        let key = layer_core::raster::TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: [col, 0] };
        let expected_px = ref_data.tiles[&key].wait_backing().unwrap().decode_on_worker().unwrap();
        let actual_px = got_data.tiles[&key].wait_backing().unwrap().decode_on_worker().unwrap();
        assert_eq!(actual_px, expected_px, "discarded partial cold upload corrupted tile {col}");
    }
}

#[test]
fn randomized_stamp_sequence_matches_from_scratch_replay() {
    use layer_core::authored::{Occurrence, OccurrenceContent, PaintSource, RecordChange};
    use layer_core::PortableId;
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn usize(&mut self, upper: usize) -> usize {
            (self.next() as usize) % upper
        }
        fn f32(&mut self) -> f32 {
            ((self.next() >> 40) as f32) / ((1u64 << 24) as f32)
        }
    }

    #[derive(Clone)]
    struct RefStroke {
        stroke_id: StrokeId,
        layer: usize,
        brush: layer_core::BrushSnapshot,
        tool: layer_core::StrokeTool,
        events: Vec<PenEvent>,
        rest_ticks: Vec<u64>,
        refuse_after_event: Option<usize>,
    }

    let extent = [1024u32, 512];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let make_two_layer_doc = || {
        let mut doc = doc_with_color(extent, color);
        let paint2 = doc
            .artwork
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: extent,
                    raster: Default::default(),
                    base: None,
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let occ2 = doc
            .artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(paint2), "Layer 2"),
            )
            .unwrap();
        let stack = doc.composition().result;
        doc.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, occ2);
        let edit = layer_core::Edit::Stack(RecordChange {
            handle: stack,
            id: doc.artwork.stacks.id(stack).unwrap(),
            value: doc.artwork.stacks.get(stack).cloned(),
        });
        doc.apply(edit).unwrap();
        let occs = [doc.scene().order()[0], doc.scene().order()[1]];
        let targets = [
            doc.scene().source_target(occs[0]).unwrap(),
            doc.scene().source_target(occs[1]).unwrap(),
        ];
        doc.working.occurrence = Some(occs[0]);
        doc.working.target = Some(targets[0]);
        (doc, occs, targets)
    };

    let make_engine = |doc| {
        let view = crate::test_support::view(extent);
        let (input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut engine = CanvasEngine::new(
            r,
            doc,
            consumer,
            view,
            ViewTransform { revision: 0, surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] },
        )
        .unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        (input, engine)
    };

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_input()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let select_layer = |engine: &mut CanvasEngine<WgpuRasterizer>, occ: layer_core::OccurrenceHandle, _tgt: SourceTarget| {
        if engine.document().working.occurrence == Some(occ) {
            return;
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            match engine.set_active_layer(occ) {
                Ok(()) => break,
                Err(layer_core::DocumentError::InvalidLayerOperation(_)) => {
                    assert!(Instant::now() < deadline);
                    engine.render_frame().unwrap();
                    engine.backend_mut().wait_idle().unwrap();
                }
                Err(err) => panic!("unexpected set_active_layer error: {err:?}"),
            }
        }
    };

    let apply_stroke_refusal_mode = |engine: &mut CanvasEngine<WgpuRasterizer>,
                                     input: &mut layer_engine::InputProducer<PenEvent>,
                                     stroke: &RefStroke,
                                     occs: [layer_core::OccurrenceHandle; 2],
                                     targets: [SourceTarget; 2],
                                     discard_idx: Option<usize>,
                                     feedback: bool| {
        select_layer(engine, occs[stroke.layer], targets[stroke.layer]);
        engine.set_brush(stroke.brush.clone()).unwrap();
        engine.set_tool(stroke.tool);
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: feedback,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        let mut saved_caps: Vec<(usize, u32)> = Vec::new();
        let mut saved_paint_limit: Option<u64> = None;
        for (idx, &ev) in stroke.events.iter().enumerate() {
            let refusals_before = engine.metrics().stroke_memory_refusals;
            if stroke.refuse_after_event == Some(idx) {
                engine.backend_mut().stamp.reclaim_completed();
                for m in 0..StorageMode::COUNT {
                    if let Some(pool) = engine.backend_mut().stamp.pools[m].as_mut() {
                        saved_caps.push((m, pool.max_slots()));
                        let reserved = pool.reserved_slots().max(pool.active_slots()).max(1);
                        pool.set_max_slots(reserved);
                    }
                }
                let tier = &engine.backend().raster_tiers.raster;
                saved_paint_limit = Some(tier.limit());
                tier.set_limit(0, 0);
            }
            input.push(ev).unwrap();
            let deadline = Instant::now() + Duration::from_secs(15);
            while engine.has_pending_input()
                || (stroke.refuse_after_event == Some(idx) && engine.metrics().stroke_memory_refusals == refusals_before)
            {
                engine.render_frame_at(ev.timestamp_ns).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                assert!(Instant::now() < deadline);
            }
            if discard_idx == Some(idx) && ev.phase != PenPhase::Up {
                engine.backend_mut().test.discard_frame = true;
                engine.render_frame_at(ev.timestamp_ns).unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
            if idx == 0 {
                for &rt in &stroke.rest_ticks {
                    let deadline = Instant::now() + Duration::from_secs(15);
                    loop {
                        engine.render_frame_at(rt).unwrap();
                        engine.backend_mut().wait_idle().unwrap();
                        if !engine.has_pending_document_edits() {
                            break;
                        }
                        assert!(Instant::now() < deadline);
                    }
                }
            }
            if stroke.refuse_after_event == Some(idx) {
                if let Some(limit) = saved_paint_limit.take() {
                    engine.backend().raster_tiers.raster.set_limit(limit, 0);
                }
                for (m, cap) in saved_caps.drain(..) {
                    if let Some(pool) = engine.backend_mut().stamp.pools[m].as_mut() {
                        pool.set_max_slots(cap);
                    }
                }
                break;
            }
        }
    };

    let replay_reference = |strokes: &[RefStroke]| -> Vec<[f32; 4]> {
        let (doc, occs, targets) = make_two_layer_doc();
        let (mut input, mut ref_engine) = make_engine(doc);
        settle(&mut ref_engine);
        for s in strokes {
            while ref_engine.document().next_stroke_id().0 < s.stroke_id.0 {
                let _ = ref_engine.allocate_stroke_id();
            }
            assert_eq!(ref_engine.document().next_stroke_id(), s.stroke_id);
            apply_stroke_refusal_mode(&mut ref_engine, &mut input, s, occs, targets, None, false);
            settle(&mut ref_engine);
        }
        canonical_pixels(ref_engine.backend_mut())
    };

    const SEEDS: [u64; 5] = [0x5EED_1001, 0x5EED_2002, 0x5EED_3003, 0x5EED_4004, 0x5EED_5005];
    for seed in SEEDS {
        let mut rng = Rng(seed);
        let (doc, occs, targets) = make_two_layer_doc();
        let (mut input, mut engine) = make_engine(doc);
        settle(&mut engine);

        let mut history: Vec<RefStroke> = Vec::new();
        let mut cursor: usize = 0;
        let mut seq = 1u64;
        let mut clock = 10_000_000u64;
        let mut active_layer = 0usize;
        let store_path = std::env::temp_dir().join(format!(
            "capy-stamp-rand-{}-{seed:x}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&store_path);
        let mut session_store = pollster::block_on(
            layer_core::package::session_store::SessionStore::open_with_cache(
                &store_path,
                crate::test_support::tile_read_cache(),
            ),
        )
        .unwrap();

        for op in 0..18usize {
            let action = if op < 2 { 0 } else { rng.usize(10) };
            match action {
                0..=4 => {
                    let kind = rng.usize(4);
                    let (mut brush, tool) = match kind {
                        0 => (default_brush(DefaultBrushPreset::Paintbrush), layer_core::StrokeTool::Brush),
                        1 => (default_brush(DefaultBrushPreset::MultiplyGlaze), layer_core::StrokeTool::Brush),
                        2 => (stamp_brush(DefaultBrushPreset::Eraser), layer_core::StrokeTool::Eraser),
                        _ => {
                            let mut b = default_brush(DefaultBrushPreset::Spray);
                            b.path.continuous_rate_hz = 60.0;
                            (b, layer_core::StrokeTool::Brush)
                        }
                    };
                    brush.diameter = 96.0 + rng.f32() * 64.0;
                    brush.stabilization.strength = 0.0;
                    brush.taper.mode = layer_core::TaperMode::Off;
                    brush.color_rgba_linear = [
                        0.15 + rng.f32() * 0.75,
                        0.15 + rng.f32() * 0.75,
                        0.15 + rng.f32() * 0.75,
                        1.0,
                    ];
                    let y0 = 80.0 + rng.f32() * 352.0;
                    let y1 = 80.0 + rng.f32() * 352.0;
                    let steps = 8usize;
                    let mut events = Vec::with_capacity(steps + 1);
                    let mut rest_ticks = Vec::new();
                    for s in 0..=steps {
                        let t = s as f32 / steps as f32;
                        let phase = if s == 0 {
                            PenPhase::Down
                        } else if s == steps {
                            PenPhase::Up
                        } else {
                            PenPhase::Move
                        };
                        clock += 10_000_000;
                        events.push(PenEvent {
                            device_id: 1,
                            sequence: seq,
                            timestamp_ns: clock,
                            view_revision: 0,
                            phase,
                            tool: ToolKind::Pen,
                            surface_position: Point {
                                x: 64.0 + 896.0 * t,
                                y: y0 + (y1 - y0) * t,
                            },
                            pressure: if phase == PenPhase::Up { 0.0 } else { 0.85 },
                            tilt_radians: [0.0; 2],
                            twist_radians: 0.0,
                            distance: 0.0,
                            flags: SampleFlags::PRIMARY,
                        });
                        seq += 1;
                        if s == 0 && kind == 3 {
                            clock += 140_000_000;
                            rest_ticks.push(clock);
                            clock += 50_000_000;
                            rest_ticks.push(clock);
                        }
                    }
                    let do_refusal = op > 2 && rng.usize(5) == 0 && kind < 2;
                    let refuse_after_event = do_refusal.then_some(4);
                    let discard_mid_stroke = (!do_refusal && rng.usize(4) == 0).then_some(3);
                    let discard_merge_chunk = !do_refusal && rng.usize(3) == 0;
                    let feedback = !do_refusal && rng.usize(2) == 0;
                    let stroke_id = engine.document().next_stroke_id();
                    let stroke = RefStroke {
                        stroke_id,
                        layer: active_layer,
                        brush,
                        tool,
                        events,
                        rest_ticks,
                        refuse_after_event,
                    };
                    let committed_before = engine.metrics().committed_strokes;
                    apply_stroke_refusal_mode(
                        &mut engine,
                        &mut input,
                        &stroke,
                        occs,
                        targets,
                        discard_mid_stroke,
                        feedback,
                    );
                    if discard_merge_chunk && engine.backend().stamp.merge_pending() {
                        let backend = engine.backend_mut();
                        let mut dropped = submission::CommandEncoder::new(
                            &backend.device,
                            &wgpu::CommandEncoderDescriptor { label: Some("randomized discarded merge chunk") },
                        );
                        let _ = backend.step_stamp_merge(&mut dropped);
                        drop(dropped);
                        backend.reconcile_stamp_frame();
                    }
                    let partial = rng.usize(3);
                    for _ in 0..partial {
                        engine.render_frame().unwrap();
                        engine.backend_mut().wait_idle().unwrap();
                    }
                    if engine.metrics().committed_strokes > committed_before {
                        history.truncate(cursor);
                        history.push(stroke);
                        cursor = history.len();
                    }
                }
                5 | 6 => {
                    if cursor > 0 {
                        let deadline = Instant::now() + Duration::from_secs(20);
                        loop {
                            match engine.undo() {
                                Ok(done) => {
                                    assert!(done, "seed={seed:#x} op={op}: undo");
                                    break;
                                }
                                Err(layer_core::DocumentError::InvalidLayerOperation(_)) => {
                                    assert!(Instant::now() < deadline);
                                    engine.render_frame().unwrap();
                                    engine.backend_mut().wait_idle().unwrap();
                                }
                                Err(err) => panic!("seed={seed:#x} op={op}: undo error {err:?}"),
                            }
                        }
                        cursor -= 1;
                        if rng.usize(2) == 0 {
                            settle(&mut engine);
                        }
                    }
                }
                7 => {
                    if cursor < history.len() {
                        let deadline = Instant::now() + Duration::from_secs(20);
                        loop {
                            match engine.redo() {
                                Ok(done) => {
                                    assert!(done, "seed={seed:#x} op={op}: redo");
                                    break;
                                }
                                Err(layer_core::DocumentError::InvalidLayerOperation(_)) => {
                                    assert!(Instant::now() < deadline);
                                    engine.render_frame().unwrap();
                                    engine.backend_mut().wait_idle().unwrap();
                                }
                                Err(err) => panic!("seed={seed:#x} op={op}: redo error {err:?}"),
                            }
                        }
                        cursor += 1;
                        if rng.usize(2) == 0 {
                            settle(&mut engine);
                        }
                    }
                }
                8 => {
                    active_layer = 1 - active_layer;
                    select_layer(&mut engine, occs[active_layer], targets[active_layer]);
                }
                _ => {
                    settle(&mut engine);
                    let captured = engine.capture_session(1).unwrap();
                    let cancel = std::sync::atomic::AtomicBool::new(false);
                    pollster::block_on(session_store.make_durable(&captured.retained_tiles(), &cancel))
                        .unwrap();
                    pollster::block_on(session_store.checkpoint(
                        &captured,
                        layer_core::package::session::SessionMetadata {
                            value: Default::default(),
                            profiles: Vec::new(),
                        },
                        &cancel,
                    ))
                    .unwrap();
                    let restored_editor = pollster::block_on(session_store.load(Default::default(), &cancel))
                        .unwrap()
                        .unwrap()
                        .editor;
                    let (new_input, mut new_engine) = make_engine(restored_editor.document().clone());
                    new_engine.restore_editor(restored_editor).unwrap();
                    settle(&mut new_engine);
                    input = new_input;
                    engine = new_engine;
                }
            }
            if !engine.has_pending_document_edits() {
                assert_eq!(engine.can_undo(), cursor > 0, "seed={seed:#x} op={op}: can_undo");
                assert_eq!(engine.can_redo(), cursor < history.len(), "seed={seed:#x} op={op}: can_redo");
            }
        }

        settle(&mut engine);
        let actual_final = canonical_pixels(engine.backend_mut());
        let expected_final = replay_reference(&history[..cursor]);
        let max_err = crate::test_support::max_error(&actual_final, &expected_final);
        assert!(
            max_err < 1e-4,
            "seed={seed:#x}: final pixels differ from from-scratch replay by {max_err}"
        );

        while cursor > 0 {
            assert!(engine.undo().unwrap());
            cursor -= 1;
        }
        settle(&mut engine);
        let blank_actual = canonical_pixels(engine.backend_mut());
        let blank_expected = replay_reference(&[]);
        assert_eq!(blank_actual, blank_expected, "seed={seed:#x}: full undo must restore blank canvas");

        while cursor < history.len() {
            assert!(engine.redo().unwrap());
            settle(&mut engine);
            cursor += 1;
        }
        settle(&mut engine);
        let redone_actual = canonical_pixels(engine.backend_mut());
        let redone_expected = replay_reference(&history);
        let redo_err = crate::test_support::max_error(&redone_actual, &redone_expected);
        assert!(
            redo_err < 1e-4,
            "seed={seed:#x}: full redo differs from from-scratch replay by {redo_err}"
        );
        drop(engine);
        drop(session_store);
        let _ = std::fs::remove_dir_all(&store_path);
    }
}

#[test]
fn per_frame_stamp_display_work_is_bounded_by_frame_damage() {
    use layer_core::authored::{Occurrence, OccurrenceContent, PaintBase, PaintSource, RecordChange};
    use layer_core::color::source::rgba8_source;
    use layer_core::PortableId;
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [4248u32, 2832];
    let zoom = 0.464f32;
    let inv_zoom = 1.0 / zoom;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [inv_zoom, 0.0, 0.0, inv_zoom, 0.0, 0.0],
    };

    let make_doc = || {
        let mut doc = paint_document(extent, "Paint");
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = BlendSpace::Perceptual;
        let photo = rgba8_source(extent, |x, y| {
            [40u8.wrapping_add((x / 17) as u8), 120u8.wrapping_add((y / 13) as u8), 200, 255]
        });
        let photo_paint = doc
            .artwork
            .paint
            .insert(
                PortableId::random(),
                PaintSource {
                    domain: extent,
                    raster: Default::default(),
                    base: Some(PaintBase::new(photo.into())),
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let photo_occ = doc
            .artwork
            .occurrences
            .insert(
                PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(photo_paint), "Photo"),
            )
            .unwrap();
        let stack = doc.composition().result;
        doc.artwork.stacks.get_mut(stack).unwrap().entries.push(photo_occ);
        let edit = layer_core::Edit::Stack(RecordChange {
            handle: stack,
            id: doc.artwork.stacks.id(stack).unwrap(),
            value: doc.artwork.stacks.get(stack).cloned(),
        });
        doc.apply(edit).unwrap();
        let working = doc.scene().order()[0];
        let tid = doc.scene().source_target(working).unwrap();
        doc.working.occurrence = Some(working);
        doc.working.target = Some(tid);
        (doc, tid)
    };

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| -> usize {
        let mut frames = 0usize;
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || !engine.backend().display_published()
            || engine.backend().navigator.pending()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            frames += 1;
        }
        frames
    };

    struct Case {
        label: &'static str,
        preset: DefaultBrushPreset,
        diameter: f32,
        min_stroke_pages: usize,
        max_late_pages: usize,
        max_live_reads: u64,
        max_live_passes: u64,
        max_settle_first_reads: u64,
        max_settle_first_px: u64,
        max_capture_px: u64,
        max_merge_steps: usize,
    }

    for case in [
        Case {
            label: "Paintbrush256",
            preset: DefaultBrushPreset::Paintbrush,
            diameter: 256.0,
            min_stroke_pages: 32,
            max_late_pages: 18,
            max_live_reads: 600_000,
            max_live_passes: 10,
            max_settle_first_reads: 500_000,
            max_settle_first_px: 1_400_000,
            max_capture_px: 1_000_000,
            max_merge_steps: 4,
        },
        Case {
            label: "Spray256",
            preset: DefaultBrushPreset::Spray,
            diameter: 256.0,
            min_stroke_pages: 90,
            max_late_pages: 58,
            max_live_reads: 2_450_000,
            max_live_passes: 10,
            max_settle_first_reads: 2_850_000,
            max_settle_first_px: 1_200_000,
            max_capture_px: 2_350_000,
            max_merge_steps: 6,
        },
        Case {
            label: "Paintbrush1024",
            preset: DefaultBrushPreset::Paintbrush,
            diameter: 1024.0,
            min_stroke_pages: 80,
            max_late_pages: 50,
            max_live_reads: 2_300_000,
            max_live_passes: 10,
            max_settle_first_reads: 2_800_000,
            max_settle_first_px: 1_000_000,
            max_capture_px: 2_200_000,
            max_merge_steps: 6,
        },
    ] {
        let (doc, tid) = make_doc();
        let (mut input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
        let mut brush = default_brush(case.preset);
        brush.diameter = case.diameter;
        engine.set_brush(brush).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: true,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        settle(&mut engine);

        let cx = 2124.0 * zoom;
        let cy = 1416.0 * zoom;
        let rx = 310.0f32;
        let ry = 150.0f32;
        let steps = 80usize;
        let mut ts = 10_000_000u64;
        let mut max_late_pages = 0usize;
        let mut max_reads = 0u64;
        let mut max_passes = 0u64;
        let mut max_stroke_pages = 0usize;
        let mut contact_ids = std::collections::BTreeSet::new();
        for step in 0..=steps {
            let angle = std::f32::consts::TAU * (step as f32 / steps as f32);
            let phase = if step == 0 {
                PenPhase::Down
            } else if step == steps {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            input
                .push(PenEvent {
                    device_id: 1,
                    sequence: step as u64 + 1,
                    timestamp_ns: ts,
                    view_revision: 0,
                    phase,
                    tool: ToolKind::Pen,
                    surface_position: Point {
                        x: cx + rx * angle.cos(),
                        y: cy + ry * angle.sin(),
                    },
                    pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    flags: SampleFlags::PRIMARY,
                })
                .unwrap();
            ts += 5_000_000;
            let reads_before = engine.backend().metrics.display_reduction_reads;
            let passes_before = engine.backend().metrics.command_passes;
            while engine.has_pending_input() {
                engine.render_frame_at(ts).unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
            let pages = engine.backend().metrics.frame_composited_pages.len();
            let reads = engine.backend().metrics.display_reduction_reads - reads_before;
            let passes = engine.backend().metrics.command_passes - passes_before;
            if let Some(id) = engine.backend().scale_display.as_ref().and_then(|c| c.contact_id()) {
                contact_ids.insert(id);
            }
            let stroke_pages = engine.backend().stamp.committed_page_generations(tid).map_or(0, |m| m.len());
            max_stroke_pages = max_stroke_pages.max(stroke_pages);
            if step > 5 && step < steps {
                max_reads = max_reads.max(reads);
                max_passes = max_passes.max(passes);
            }
            if step >= 70 && step < steps {
                max_late_pages = max_late_pages.max(pages);
            }
        }

        assert_eq!(contact_ids.len(), 1, "{}: contact broke mid-stroke ({contact_ids:?})", case.label);
        assert!(
            max_stroke_pages >= case.min_stroke_pages,
            "{}: expected >= {} stroke pages, got {max_stroke_pages}",
            case.label,
            case.min_stroke_pages
        );
        assert!(
            max_late_pages <= case.max_late_pages,
            "{}: late-stroke composed pages {max_late_pages} exceeded bound {} (stroke_pages={max_stroke_pages})",
            case.label,
            case.max_late_pages
        );
        assert!(
            max_reads <= case.max_live_reads,
            "{}: per-frame reduction reads {max_reads} exceeded bound {}",
            case.label,
            case.max_live_reads
        );
        assert!(
            max_passes <= case.max_live_passes,
            "{}: per-frame GPU passes {max_passes} exceeded bound {}",
            case.label,
            case.max_live_passes
        );

        let mut merge_steps = 0usize;
        let mut merge_commit_px = 0u64;
        let mut merge_commit_reads = 0u64;
        let mut settle_first_px = None;
        let mut settle_first_reads = None;
        let mut capture_px = 0u64;
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || !engine.backend().display_published()
            || engine.backend().navigator.pending()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline, "{}: settle timed out", case.label);
            let merging_before = engine.backend().stamp.merge_pending();
            let px_before = engine.backend().metrics.composited_pixels;
            let reads_before = engine.backend().metrics.display_reduction_reads;
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            let dp = engine.backend().metrics.composited_pixels - px_before;
            let dr = engine.backend().metrics.display_reduction_reads - reads_before;
            if settle_first_reads.is_none() {
                settle_first_px = Some(dp);
                settle_first_reads = Some(dr);
            } else if merging_before {
                merge_steps += 1;
                if engine.backend().stamp.merge_pending() {
                    merge_commit_px += dp;
                    merge_commit_reads += dr;
                } else {
                    capture_px += dp;
                }
            } else {
                capture_px += dp;
            }
        }
        let first_px = settle_first_px.unwrap_or(0);
        let first_reads = settle_first_reads.unwrap_or(0);
        assert!(
            merge_steps <= case.max_merge_steps,
            "{}: cooperative merge took {merge_steps} steps, expected <= {}",
            case.label,
            case.max_merge_steps
        );
        assert_eq!(merge_commit_px, 0, "{}: merge steps must not recompose display", case.label);
        assert_eq!(merge_commit_reads, 0, "{}: merge steps must not re-reduce source pages", case.label);
        assert!(
            first_reads <= case.max_settle_first_reads,
            "{}: pen-up preview clear reads {first_reads} exceeded bound {}",
            case.label,
            case.max_settle_first_reads
        );
        assert!(
            first_px <= case.max_settle_first_px,
            "{}: pen-up preview clear pixels {first_px} exceeded bound {}",
            case.label,
            case.max_settle_first_px
        );
        assert!(
            capture_px <= case.max_capture_px,
            "{}: capture recomposition pixels {capture_px} exceeded bound {}",
            case.label,
            case.max_capture_px
        );

        let settled_display = engine.backend_mut().readback_srgb_rgba8().unwrap();
        let cold_doc = engine.document().clone();
        let (_cold_in, cold_consumer) = input_queue(16);
        let cold_r = WgpuRasterizer::new_native_headless(cold_doc.composition().color).unwrap();
        let mut cold_engine = CanvasEngine::new(cold_r, cold_doc, cold_consumer, fit_view, view_xform).unwrap();
        settle(&mut cold_engine);
        let cold_display = cold_engine.backend_mut().readback_srgb_rgba8().unwrap();
        let max_diff = settled_display
            .iter()
            .zip(cold_display.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 1,
            "{}: settled display differed from cold display by {max_diff}",
            case.label
        );
    }
}

fn oracle_sample_r8(bytes: &[u8], w: u32, h: u32, u: f64, v: f64, repeat: bool) -> f64 {
    let wf = f64::from(w);
    let hf = f64::from(h);
    let (u, v) = if repeat {
        (u.rem_euclid(1.0), v.rem_euclid(1.0))
    } else {
        (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0))
    };
    let fx = u * wf - 0.5;
    let fy = v * hf - 0.5;
    let x0 = fx.floor() as i64;
    let y0 = fy.floor() as i64;
    let tx = fx - x0 as f64;
    let ty = fy - y0 as f64;
    let at = |x: i64, y: i64| -> f64 {
        let xi = if repeat {
            x.rem_euclid(i64::from(w)) as usize
        } else {
            x.clamp(0, i64::from(w) - 1) as usize
        };
        let yi = if repeat {
            y.rem_euclid(i64::from(h)) as usize
        } else {
            y.clamp(0, i64::from(h) - 1) as usize
        };
        f64::from(bytes[yi * w as usize + xi]) / 255.0
    };
    let a = at(x0, y0) * (1.0 - tx) + at(x0 + 1, y0) * tx;
    let b = at(x0, y0 + 1) * (1.0 - tx) + at(x0 + 1, y0 + 1) * tx;
    a * (1.0 - ty) + b * ty
}

fn oracle_adjust_grain(raw: f64, brightness: f64, contrast: f64, invert: bool) -> f64 {
    let inv = if invert { 1.0 - raw } else { raw };
    let c = if contrast > 0.0 {
        1.0 / (1.0 - contrast * 0.9).max(0.05)
    } else {
        1.0 + contrast
    };
    ((inv - 0.5) * c + 0.5 + brightness).clamp(0.0, 1.0)
}

fn oracle_bitmap_tip(world: [f64; 2], dab: &Dab, bytes: &[u8], side: u32) -> f64 {
    let rx = f64::from(dab.radii[0].max(0.005));
    let ry = f64::from(dab.radii[1].max(0.005));
    let [cos, sin] = [f64::from(dab.rotation[0]), f64::from(dab.rotation[1])];
    let dx = world[0] - f64::from(dab.center.x);
    let dy = world[1] - f64::from(dab.center.y);
    let lx = (dx * cos + dy * sin) / rx;
    let ly = (-dx * sin + dy * cos) / ry;
    if lx.abs() >= 1.0 || ly.abs() >= 1.0 {
        return 0.0;
    }
    oracle_sample_r8(bytes, side, side, lx * 0.5 + 0.5, ly * 0.5 + 0.5, false)
}

#[test]
fn m2_grain_modes_tone_moving_gradual_and_particle_binning_match_f64_oracle() {
    let extent = [256, 256];
    let style_bin = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let small_particles: Vec<Dab> = (0..100)
        .map(|i| {
            let x = 24.0 + (i % 10) as f32 * 22.0;
            let y = 24.0 + (i / 10) as f32 * 22.0;
            make_dab([x, y], 6.0, [0.2, 0.4, 0.8, 1.0], 0.5, 0.8)
        })
        .collect();
    let binned_small = bin_dabs(
        &style_bin,
        &small_particles,
        extent,
        TipMetrics { side: 1, coverage: &[1.0], ..Default::default() },
        RgbSpace::Srgb,
        StorageMode::Scalar,
        0.0,
        [1.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 1.0],
        [1, 1],
        None,
    );
    assert_eq!(binned_small.tile_size, 16);

    let mut mixed = small_particles.clone();
    mixed.push(make_dab([128.0, 128.0], 96.0, [0.2, 0.4, 0.8, 1.0], 0.5, 0.8));
    let binned_mixed = bin_dabs(
        &style_bin,
        &mixed,
        extent,
        TipMetrics { side: 1, coverage: &[1.0], ..Default::default() },
        RgbSpace::Srgb,
        StorageMode::Scalar,
        0.0,
        [1.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 1.0],
        [1, 1],
        None,
    );
    assert_eq!(binned_mixed.tile_size, 16);

    let big = [make_dab([256.0, 256.0], 220.0, [0.2, 0.4, 0.8, 1.0], 0.5, 0.8)];
    let binned_big = bin_dabs(
        &style_bin,
        &big,
        [512, 512],
        TipMetrics { side: 1, coverage: &[1.0], ..Default::default() },
        RgbSpace::Srgb,
        StorageMode::Scalar,
        0.0,
        [1.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 1.0],
        [1, 1],
        None,
    );
    assert_eq!(binned_big.tile_size, 64);

    let unfed = [
        make_dab([64.0, 64.0], 20.0, [0.5, 0.5, 0.5, 0.0], 0.8, 0.5),
        make_dab([96.0, 64.0], 20.0, [0.5, 0.5, 0.5, 1.0], 0.0, 0.5),
    ];
    let binned_unfed = bin_dabs(
        &style_bin,
        &unfed,
        extent,
        TipMetrics { side: 1, coverage: &[1.0], ..Default::default() },
        RgbSpace::Srgb,
        StorageMode::Scalar,
        0.0,
        [1.0, 1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 1.0],
        [1, 1],
        None,
    );
    assert!(binned_unfed.sub_tiles.is_empty());

    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::F32,
    };
    let doc = doc_with_color([128, 128], color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let grain_id = AssetId::from("test:m2-grain-tex");
    let gside = 32u32;
    let grain_bytes: Vec<u8> = (0..gside * gside)
        .map(|i| {
            let x = (i % gside) as f64 / f64::from(gside);
            let y = (i / gside) as f64 / f64::from(gside);
            let v = 0.5 + 0.35 * (std::f64::consts::TAU * x).sin() * (std::f64::consts::TAU * y).cos()
                + 0.12 * (std::f64::consts::TAU * (x + y)).cos();
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect();
    r.prepare_asset(
        &grain_id,
        HostImage {
            width: gside,
            height: gside,
            stride: gside,
            format: PixelFormat::R8Unorm,
            bytes: &grain_bytes,
        },
    )
    .unwrap();

    let all_modes = [
        GrainBlendMode::Multiply,
        GrainBlendMode::Subtract,
        GrainBlendMode::Height,
        GrainBlendMode::LinearHeight,
        GrainBlendMode::Outline,
        GrainBlendMode::Burn,
        GrainBlendMode::Dodge,
        GrainBlendMode::Overlay,
        GrainBlendMode::Darken,
        GrainBlendMode::HardMix,
        GrainBlendMode::Compare,
    ];
    let mut sid = 10u64;
    for mode in all_modes {
        for placement in [GrainPlacement::CanvasFixed, GrainPlacement::PerStroke] {
            sid += 1;
            let mut style = stamp_style(BrushAccumulation::Flow, 0.9, BlendSpace::Linear, BrushBlendMode::Normal);
            style.grain = Some(BrushGrain {
                depth: 0.7,
                texture: Some(grain_id.clone()),
                placement,
                mode,
                scale: 1.0,
                rotation_radians: 0.0,
                brightness: 0.08,
                contrast: 0.25,
                invert: false,
                offset_jitter: false,
                scale_with_size: 0.0,
                rotate_with_stroke: 0.0,
                tilt_size_compression: false,
                ..BrushGrain::paper(0.7)
            });
            let mut d0 = make_dab([52.0, 64.0], 26.0, [0.7, 0.2, 0.3, 1.0], 0.65, 0.35);
            let mut d1 = make_dab([74.0, 64.0], 26.0, [0.7, 0.2, 0.3, 1.0], 0.65, 0.35);
            d0.material[0] = 0.7;
            d1.material[0] = 0.7;
            let dabs = [d0, d1];
            submit_ready(
                &mut r,
                FramePacket {
                    reset_layers: true,
                    dabs: &dabs,
                    dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), [128, 128])],
                    ..packet(doc.scene(), [128, 128])
                },
            )
            .unwrap();
            let live = canonical_pixels(&mut r);
            submit_settled(
                &mut r,
                FramePacket {
                    dabs: &[],
                    dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), [128, 128])],
                    ..packet(doc.scene(), [128, 128])
                },
            );
            let merged = canonical_pixels(&mut r);
            assert_eq!(live, merged, "{mode:?} {placement:?}: live != merged");
            for (x, y) in [(52u32, 64u32), (63, 64), (38, 64), (78, 52)] {
                let world = [f64::from(x) + 0.5, f64::from(y) + 0.5];
                let raw_g = oracle_sample_r8(&grain_bytes, gside, gside, world[0] / f64::from(gside), world[1] / f64::from(gside), true);
                let g = oracle_adjust_grain(raw_g, 0.08, 0.25, false);
                let mut a = 0.0_f64;
                for dab in &dabs {
                    let tip = oracle_analytic_mask(world, dab, false);
                    let m = if placement == GrainPlacement::CanvasFixed {
                        mode.apply(tip, g, 0.7)
                    } else {
                        tip
                    };
                    let w = (f64::from(dab.flow) * m).clamp(0.0, 1.0);
                    a = a + (1.0 - a) * w;
                }
                if placement == GrainPlacement::PerStroke && a > 0.0 {
                    a = mode.apply(a, g, 0.7);
                }
                let expected_a = (a * 0.9).clamp(0.0, 1.0);
                let got = pixel_at(&merged, 128, x, y);
                let tol = if mode == GrainBlendMode::HardMix || mode == GrainBlendMode::Compare { 0.02 } else { 3e-3 };
                assert!(
                    (f64::from(got[3]) - expected_a).abs() <= tol,
                    "{mode:?} {placement:?} at ({x},{y}): got {} expected {expected_a}",
                    got[3]
                );
            }
        }
    }

    sid += 1;
    let mut moving_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    moving_style.grain = Some(BrushGrain {
        depth: 0.75,
        texture: Some(grain_id.clone()),
        placement: GrainPlacement::Moving,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        rotation_radians: 0.0,
        brightness: 0.05,
        contrast: 0.2,
        invert: false,
        offset_jitter: false,
        scale_with_size: 0.8,
        rotate_with_stroke: 1.0,
        tilt_size_compression: true,
        ..BrushGrain::paper(0.75)
    });
    let mut md0 = make_dab([50.0, 64.0], 24.0, [0.8, 0.3, 0.1, 1.0], 0.7, 0.4);
    md0.material[0] = 0.75;
    md0.contact[1] = 0.5;
    md0.previous_contact = [0.0, 0.0, 0.6, 32.0];
    let mut md1 = make_dab([76.0, 64.0], 18.0, [0.2, 0.7, 0.4, 1.0], 0.7, 0.4);
    md1.material[0] = 0.75;
    md1.contact[1] = 0.2;
    md1.previous_contact = [0.0, 0.0, -0.4, 32.0];
    let mdabs = [md0, md1];
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &mdabs,
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 2, moving_style.clone(), [128, 128])],
            ..packet(doc.scene(), [128, 128])
        },
    )
    .unwrap();
    let live_m = canonical_pixels(&mut r);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, true, 0, 0, moving_style.clone(), [128, 128])],
            ..packet(doc.scene(), [128, 128])
        },
    );
    let merged_m = canonical_pixels(&mut r);
    assert_eq!(live_m, merged_m, "Moving grain: live != merged");
    let grain_tile = [f32::from(gside as u16), f32::from(gside as u16), 0.0, 0.0];
    let grain_axes = [1.0, 0.0, 0.0, 1.0];
    for (x, y) in [(50u32, 64u32), (62, 64), (76, 64)] {
        let world = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        let mut st = [0.0_f64; 4];
        for dab in &mdabs {
            let tip = oracle_analytic_mask(world, dab, false);
            if tip <= 0.0 {
                continue;
            }
            let xf = dab_moving_grain_xform(&moving_style, dab, grain_tile, grain_axes, [gside, gside], 0).0;
            let dp = [world[0] - f64::from(dab.center.x), world[1] - f64::from(dab.center.y)];
            let u = dp[0] * f64::from(xf[0]) + dp[1] * f64::from(xf[1]);
            let v = dp[0] * f64::from(xf[2]) + dp[1] * f64::from(xf[3]);
            let raw_g = oracle_sample_r8(&grain_bytes, gside, gside, u, v, true);
            let g = oracle_adjust_grain(raw_g, 0.05, 0.2, false);
            let m = GrainBlendMode::Multiply.apply(tip, g, 0.75);
            let rgb = [
                f64::from(dab.color_rgba_linear[0]),
                f64::from(dab.color_rgba_linear[1]),
                f64::from(dab.color_rgba_linear[2]),
            ];
            st = oracle_step_color(BrushAccumulation::Flow, st, rgb, f64::from(dab.flow) * m, 1.0);
        }
        let got = pixel_at(&merged_m, 128, x, y);
        for c in 0..4 {
            assert!((f64::from(got[c]) - st[c]).abs() < 3e-3, "Moving ch {c} at ({x},{y})");
        }
    }

    for varying in [false, true] {
        sid += 1;
        let gstyle = stamp_style(BrushAccumulation::Gradual, 0.85, BlendSpace::Linear, BrushBlendMode::Normal);
        let c1 = if varying { [0.1, 0.8, 0.3, 1.0] } else { [0.9, 0.2, 0.1, 1.0] };
        let gdabs = [
            make_dab([56.0, 64.0], 24.0, [0.9, 0.2, 0.1, 1.0], 0.6, 0.5),
            make_dab([68.0, 64.0], 24.0, c1, 0.5, 0.5),
            make_dab([62.0, 64.0], 20.0, [0.9, 0.2, 0.1, 1.0], 0.4, 0.5),
        ];
        submit_ready(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &gdabs,
                dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 3, gstyle.clone(), [128, 128])],
                ..packet(doc.scene(), [128, 128])
            },
        )
        .unwrap();
        let live_g = canonical_pixels(&mut r);
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, true, 0, 0, gstyle.clone(), [128, 128])],
                ..packet(doc.scene(), [128, 128])
            },
        );
        let merged_g = canonical_pixels(&mut r);
        assert_eq!(live_g, merged_g, "Gradual varying={varying}: live != merged");
        for (x, y) in [(56u32, 64u32), (62, 64), (72, 64)] {
            let (pig, a) = oracle_stroke_pixel(
                [f64::from(x) + 0.5, f64::from(y) + 0.5],
                BrushAccumulation::Gradual,
                &gdabs,
                RgbSpace::Srgb,
                BlendSpace::Linear,
            );
            let ae = a * 0.85;
            let got = pixel_at(&merged_g, 128, x, y);
            assert!((f64::from(got[3]) - ae).abs() < 2e-3);
            for c in 0..3 {
                assert!((f64::from(got[c]) - pig[c] * ae).abs() < 2e-3);
            }
        }
    }
}

#[test]
fn undo_after_large_eraser_shows_restored_paint_when_settled() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [4248u32, 2832];
    let zoom = 0.21f32;
    let inv_zoom = 1.0 / zoom;
    let mut view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [inv_zoom, 0.0, 0.0, inv_zoom, 0.0, 0.0],
    };

    let mut doc = Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = BlendSpace::Perceptual;
    let working = doc.scene().order()[0];
    let tid = doc.scene().source_target(working).unwrap();
    doc.working.occurrence = Some(working);
    doc.working.target = Some(tid);

    let (mut input, consumer) = input_queue(256);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
    r.set_preparation_wake(std::sync::Arc::new(move || {
        let _ = wake_tx.send(());
    }));
    let mut engine = CanvasEngine::new(r, doc, consumer, view, view_xform).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: true,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_input()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || !engine.backend().settled()
        {
            assert!(Instant::now() < deadline);
            if engine.backend().next_frame() != layer_render::FrameDemand::Work
                && !engine.has_pending_input()
                && !engine.has_pending_document_edits()
            {
                let _ = wake_rx.recv_timeout(Duration::from_millis(50));
            }
            *ts += 16_000_000;
            engine.render_frame_at(*ts).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let mut ts = 100_000_000u64;
    let mut seq = 1u64;
    settle(&mut engine, &mut ts);

    let paint_sweep = |engine: &mut CanvasEngine<WgpuRasterizer>,
                       input: &mut layer_engine::InputProducer<PenEvent>,
                       preset: DefaultBrushPreset,
                       tool: StrokeTool,
                       ts: &mut u64,
                       seq: &mut u64| {
        let mut brush = stamp_brush(preset);
        brush.diameter = 1024.0;
        brush.color_rgba_linear = [0.02, 0.02, 0.02, 1.0];
        engine.set_brush(brush).unwrap();
        engine.set_tool(tool);
        settle(engine, ts);
        let samples = 48usize;
        let row = extent[1] as f32 * 0.5;
        for i in 0..=samples {
            let t = i as f32 / samples as f32;
            let phase = if i == 0 {
                PenPhase::Down
            } else if i == samples {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            let x = extent[0] as f32 * (0.08 + 0.84 * t);
            let y = row + 40.0 * (t * std::f32::consts::TAU).sin();
            *ts += 12_000_000;
            input
                .push(PenEvent {
                    device_id: 1,
                    sequence: *seq,
                    timestamp_ns: *ts,
                    view_revision: 0,
                    phase,
                    tool: ToolKind::Pen,
                    surface_position: Point { x: x * zoom, y: y * zoom },
                    pressure: if phase == PenPhase::Up {
                        0.0
                    } else {
                        0.15 + 0.85 * (t * std::f32::consts::PI).sin()
                    },
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    flags: SampleFlags::PRIMARY,
                })
                .unwrap();
            *seq += 1;
            while engine.has_pending_input() {
                engine.render_frame_at(*ts).unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
        }
        settle(engine, ts);
    };

    let mut presenter = crate::ViewportPresenter::for_surface(
        engine.backend(),
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    let sample_display = |r: &WgpuRasterizer, presenter: &mut crate::ViewportPresenter| -> [u8; 5] {
        let img = pollster::block_on(presenter.readback_rgba8(r, view, [0.5, 0.5, 0.5, 1.0])).unwrap();
        [0.15f32, 0.3, 0.5, 0.7, 0.85].map(|t| {
            let sx = ((extent[0] as f32 * (0.08 + 0.84 * t)) * zoom) as usize;
            let sy = ((extent[1] as f32 * 0.5 + 40.0 * (t * std::f32::consts::TAU).sin()) * zoom) as usize;
            img.bytes[sy * img.stride as usize + sx * 4]
        })
    };

    paint_sweep(&mut engine, &mut input, DefaultBrushPreset::Paintbrush, StrokeTool::Brush, &mut ts, &mut seq);
    let painted = sample_display(engine.backend(), &mut presenter);
    assert!(painted.iter().all(|&r| r < 120), "Paintbrush stroke is visible: {painted:?}");

    paint_sweep(&mut engine, &mut input, DefaultBrushPreset::Eraser, StrokeTool::Eraser, &mut ts, &mut seq);
    let erased = sample_display(engine.backend(), &mut presenter);
    assert!(erased.iter().all(|&r| r > 200), "Eraser stroke clears displayed paint: {erased:?}");

    assert!(engine.undo().unwrap());
    let mut frames = 0usize;
    let mut saw_unsettled_unpublished = false;
    loop {
        frames += 1;
        if frames > 1 && engine.backend().next_frame() != layer_render::FrameDemand::Work {
            let _ = wake_rx.recv_timeout(Duration::from_millis(50));
        }
        ts += 16_000_000;
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        let settled = engine.backend().settled();
        let published = engine.backend().display_published();
        let shown = sample_display(engine.backend(), &mut presenter);
        if !published {
            assert!(!settled, "renderer must not report settled while Undo display is unpublished");
            saw_unsettled_unpublished = true;
        }
        if settled {
            assert!(published, "settled Undo frame must have published display");
            assert!(shown.iter().all(|&r| r < 120), "settled Undo display must show restored paint: {shown:?}");
            break;
        }
        assert!(frames < 40, "Undo of 1024 px Eraser never settled: {:?}", engine.backend().outstanding_terms());
    }
    assert!(saw_unsettled_unpublished, "large Undo must exercise multi-frame display staging");
}

#[test]
fn fused_reduced_stamp_resolve_matches_settled_display_across_levels_and_formats() {
    let extent = [1024u32, 1024];
    for depth in [SampleDepth::U8, SampleDepth::F32] {
        for blend_space in [BlendSpace::Linear, BlendSpace::Perceptual] {
            for (level, zoom) in [(1u32, 0.45f32), (2u32, 0.22f32)] {
                for with_base in [false, true] {
                    for (label, mode, blend_mode, wet_edge) in [
                        ("normal", DabMode::Paint, BrushBlendMode::Normal, 0.0),
                        ("multiply", DabMode::Paint, BrushBlendMode::Multiply, 0.0),
                        ("erase", DabMode::Erase, BrushBlendMode::Normal, 0.0),
                        ("wet edge", DabMode::Paint, BrushBlendMode::Normal, 0.6),
                    ] {
                        let color = DocumentColor { space: RgbSpace::Srgb, depth };
                        let mut doc = doc_with_color(extent, color);
                        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = blend_space;
                        let tid = target(&doc);
                        let mut view = crate::test_support::view([
                            (extent[0] as f32 * zoom).round() as u32,
                            (extent[1] as f32 * zoom).round() as u32,
                        ]);
                        view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
                        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
                        let scene = doc.scene();
                        fn build_packet<'a>(
                            scene: layer_core::authored::SceneView<'a>,
                            extent: [u32; 2],
                            view: layer_render::ViewState,
                            blend_space: BlendSpace,
                            dabs: &'a [Dab],
                            batches: &'a [DabBatch],
                        ) -> FramePacket<'a> {
                            FramePacket {
                                view,
                                blend_space,
                                dabs,
                                dab_batches: batches,
                                ..packet(scene, extent)
                            }
                        }

                        if with_base {
                            let base_style = stamp_style(
                                BrushAccumulation::Flow,
                                0.85,
                                blend_space,
                                BrushBlendMode::Normal,
                            );
                            let base_dabs = [
                                make_dab([360.0, 360.0], 260.0, [0.2, 0.55, 0.85, 0.9], 0.5, 0.9),
                                make_dab([640.0, 620.0], 280.0, [0.85, 0.7, 0.2, 0.85], 0.4, 0.9),
                            ];
                            let base_batch = make_batch(
                                tid,
                                1,
                                DabBatchKind::Persistent,
                                true,
                                true,
                                0,
                                base_dabs.len() as u32,
                                base_style,
                                extent,
                            );
                            submit_settled(&mut r, build_packet(scene, extent, view, blend_space, &base_dabs, &[base_batch]));
                        } else {
                            submit_settled(&mut r, build_packet(scene, extent, view, blend_space, &[], &[]));
                        }

                        let mut style = stamp_style(BrushAccumulation::Flow, 0.8, blend_space, blend_mode);
                        style.mode = mode;
                        style.rendering.wet_edge = wet_edge;

                        let dabs = [
                            make_dab([300.0, 320.0], 170.0, [0.9, 0.2, 0.15, 0.85], 0.45, 0.8),
                            make_dab([512.0, 512.0], 190.0, [0.15, 0.75, 0.3, 0.9], 0.55, 0.85),
                            make_dab([700.0, 680.0], 160.0, [0.8, 0.3, 0.7, 0.8], 0.5, 0.8),
                        ];
                        let live_batch = make_batch(
                            tid,
                            2,
                            DabBatchKind::Persistent,
                            true,
                            false,
                            0,
                            dabs.len() as u32,
                            style.clone(),
                            extent,
                        );
                        submit_ready(&mut r, build_packet(scene, extent, view, blend_space, &dabs, &[live_batch])).unwrap();
                        complete(&r);
                        let live_pixels = r.readback_srgb_rgba8().unwrap();

                        let end_batch = make_batch(
                            tid,
                            2,
                            DabBatchKind::Persistent,
                            false,
                            true,
                            0,
                            0,
                            style,
                            extent,
                        );
                        submit_settled(&mut r, build_packet(scene, extent, view, blend_space, &[], &[end_batch]));
                        let settled_pixels = r.readback_srgb_rgba8().unwrap();

                        let max_diff = live_pixels
                            .iter()
                            .zip(settled_pixels.iter())
                            .map(|(&a, &b)| a.abs_diff(b))
                            .max()
                            .unwrap_or(0);
                        assert!(
                            max_diff <= 1,
                            "depth={depth:?} blend={blend_space:?} level={level} base={with_base} {label}: live fused reduced resolve differed from settled display by {max_diff}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn scattered_stamp_dabs_bound_reduction_reads_to_dirty_slots_and_match_settled() {
    let extent = [1024u32, 1024];
    let zoom = 0.45f32;
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut doc = doc_with_color(extent, color);
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = BlendSpace::Perceptual;
    let tid = target(&doc);
    let mut view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let scene = doc.scene();
    fn build_pkt<'a>(
        scene: layer_core::authored::SceneView<'a>,
        extent: [u32; 2],
        view: layer_render::ViewState,
        composite_all: bool,
        dabs: &'a [Dab],
        batches: &'a [DabBatch],
    ) -> FramePacket<'a> {
        FramePacket {
            view,
            blend_space: BlendSpace::Perceptual,
            composite_all,
            dabs,
            dab_batches: batches,
            ..packet(scene, extent)
        }
    }

    submit_settled(&mut r, build_pkt(scene, extent, view, true, &[], &[]));

    let style = stamp_style(BrushAccumulation::Flow, 0.85, BlendSpace::Perceptual, BrushBlendMode::Normal);
    let f1_dabs = [make_dab([128.0, 128.0], 20.0, [0.1, 0.25, 0.75, 1.0], 0.8, 0.9)];
    let f1_batches = [make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)];
    submit_ready(&mut r, build_pkt(scene, extent, view, false, &f1_dabs, &f1_batches)).unwrap();
    complete(&r);

    let f1b_dabs = [make_dab([132.0, 132.0], 20.0, [0.1, 0.25, 0.75, 1.0], 0.8, 0.9)];
    let f1b_batches = [make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)];
    submit_ready(&mut r, build_pkt(scene, extent, view, false, &f1b_dabs, &f1b_batches)).unwrap();
    complete(&r);
    let contact1 = r.scale_display.as_ref().and_then(|c| c.contact_id());
    assert!(contact1.is_some(), "stamp stroke must establish display contact");

    let reads_before_f2 = r.metrics.display_reduction_reads;
    let f2_dabs = [
        make_dab([20.0, 20.0], 12.0, [0.1, 0.25, 0.75, 1.0], 0.8, 0.9),
        make_dab([236.0, 236.0], 12.0, [0.1, 0.25, 0.75, 1.0], 0.8, 0.9),
        make_dab([20.0, 236.0], 12.0, [0.1, 0.25, 0.75, 1.0], 0.8, 0.9),
    ];
    let f2_batches = [
        make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 2, style.clone(), extent),
        make_batch(tid, 1, DabBatchKind::Preview, false, false, 2, 1, style.clone(), extent),
    ];
    submit_ready(&mut r, build_pkt(scene, extent, view, false, &f2_dabs, &f2_batches)).unwrap();
    complete(&r);
    let f2_reads = r.metrics.display_reduction_reads - reads_before_f2;
    assert_eq!(r.scale_display.as_ref().and_then(|c| c.contact_id()), contact1);
    assert!(
        f2_reads > 0 && f2_reads <= 3 * 64 * 64,
        "opposite-corner scattered dabs plus preview must read at most 3 slots (<= 12288 px), read {f2_reads}"
    );

    let reads_before_f3 = r.metrics.display_reduction_reads;
    let f3_dabs = [make_dab([236.0, 20.0], 12.0, [0.1, 0.25, 0.75, 1.0], 0.8, 0.9)];
    let f3_batches = [make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)];
    submit_ready(&mut r, build_pkt(scene, extent, view, false, &f3_dabs, &f3_batches)).unwrap();
    complete(&r);
    let f3_reads = r.metrics.display_reduction_reads - reads_before_f3;
    assert_eq!(r.scale_display.as_ref().and_then(|c| c.contact_id()), contact1);
    assert!(
        f3_reads > 0 && f3_reads <= 2 * 64 * 64,
        "preview clear plus 1 opposite-corner dab must read at most 2 slots (<= 8192 px), read {f3_reads}"
    );
    let live_display = r.readback_srgb_rgba8().unwrap();

    let end_batches = [make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)];
    submit_settled(&mut r, build_pkt(scene, extent, view, false, &[], &end_batches));
    let settled_display = r.readback_srgb_rgba8().unwrap();
    let max_diff = live_display
        .iter()
        .zip(settled_display.iter())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_diff <= 1,
        "live slot-masked display differed from settled display by {max_diff}"
    );
}

#[test]
fn empty_layer_stamp_merge_skips_companions_and_multiply_over_base_uses_fast_resolve() {
    let extent = [1536u32, 1536];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut doc = doc_with_color(extent, color);
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = BlendSpace::Perceptual;
    let tid = target(&doc);
    let mut view = crate::test_support::view([768, 768]);
    view.document_to_surface = [0.5, 0.0, 0.0, 0.5, 0.0, 0.0];
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let scene = doc.scene();
    fn build_pkt<'a>(
        scene: layer_core::authored::SceneView<'a>,
        extent: [u32; 2],
        view: layer_render::ViewState,
        dabs: &'a [Dab],
        batches: &'a [DabBatch],
    ) -> FramePacket<'a> {
        FramePacket {
            view,
            blend_space: BlendSpace::Perceptual,
            dabs,
            dab_batches: batches,
            ..packet(scene, extent)
        }
    }

    submit_settled(&mut r, build_pkt(scene, extent, view, &[], &[]));

    let mut dabs = Vec::new();
    for py in 0..6u32 {
        for px in 0..6u32 {
            dabs.push(make_dab(
                [(px * PAGE_SIZE + 128) as f32, (py * PAGE_SIZE + 128) as f32],
                80.0,
                [0.2, 0.55, 0.85, 1.0],
                0.7,
                0.85,
            ));
        }
    }
    let normal_style = stamp_style(BrushAccumulation::Flow, 0.85, BlendSpace::Perceptual, BrushBlendMode::Normal);
    submit_ready(
        &mut r,
        build_pkt(
            scene,
            extent,
            view,
            &dabs,
            &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, normal_style.clone(), extent)],
        ),
    )
    .unwrap();
    complete(&r);

    submit_ready(
        &mut r,
        build_pkt(
            scene,
            extent,
            view,
            &[],
            &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, normal_style, extent)],
        ),
    )
    .unwrap();
    complete(&r);
    assert!(r.stamp.merge_pending());
    let mut capture_steps = 0usize;
    while r.settling.is_some() || r.stamp.merge_pending() || r.has_pending_submission() {
        let in_capture = !r.stamp.merge_pending()
            && r.settling
                .as_ref()
                .is_some_and(|p| p.capture.as_ref().is_some_and(|c| !c.complete()));
        r.poll_pending(view).unwrap();
        complete(&r);
        if in_capture {
            capture_steps += 1;
        }
        if r.settling.is_none() && r.has_pending_submission() {
            complete(&r);
        }
    }
    assert!(
        capture_steps <= 1,
        "36-tile native capture with open window must batch into 1 settle step, took {capture_steps}"
    );
    let layer = r.paint_layers.iter().find(|l| l.id == tid).unwrap();
    assert_eq!(layer.pages.len(), 36);
    assert!(
        layer.pages.iter().all(|p| p.secondary.is_none() && !p.active_secondary),
        "blank-layer stamp merge must keep secondary=None on all newly created pages"
    );

    let mult_style = stamp_style(BrushAccumulation::Flow, 0.8, BlendSpace::Perceptual, BrushBlendMode::Multiply);
    let mult_dabs = [
        make_dab([128.0, 128.0], 110.0, [0.85, 0.3, 0.2, 1.0], 0.5, 0.75),
        make_dab([148.0, 140.0], 110.0, [0.85, 0.3, 0.2, 1.0], 0.5, 0.75),
    ];
    submit_ready(
        &mut r,
        build_pkt(
            scene,
            extent,
            view,
            &mult_dabs,
            &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 2, mult_style.clone(), extent)],
        ),
    )
    .unwrap();
    complete(&r);
    let transfer = r
        .source_tiles
        .borrow_mut()
        .prepare_transfer(&r.device, color.space)
        .unwrap();
    let job = r
        .stamp
        .prepare_resolve_job(
            &r.empty_view,
            &transfer,
            r.native_edit.is_some(),
            color,
            tid,
            [0, 0],
            Some(&r.empty_view),
            &r.empty_view,
            0,
            false,
            ResolveRegion::full_page(),
        )
        .unwrap();
    assert_eq!(job.route, pipelines::ResolveRoute::Fast, "MultiplyGlaze over existing base must use resolve_fast");
    let live_mult = r.readback_srgb_rgba8().unwrap();

    submit_settled(
        &mut r,
        build_pkt(scene, extent, view, &[], &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, mult_style, extent)]),
    );
    let settled_mult = r.readback_srgb_rgba8().unwrap();
    let max_diff = live_mult
        .iter()
        .zip(settled_mult.iter())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_diff <= 1,
        "MultiplyGlaze over base fast resolve differed from settled display by {max_diff}"
    );
    let touched = r
        .paint_layers
        .iter()
        .find(|l| l.id == tid)
        .unwrap()
        .pages
        .iter()
        .find(|p| p.coordinate == [0, 0])
        .unwrap();
    assert!(touched.secondary.is_none(), "bounded stamp merge replaces companion allocation on existing pages too");

    let SourceTarget::Paint(handle) = tid else { unreachable!() };
    let blank = doc.artwork.paint.get(handle).unwrap().raster.clone();
    let undo = |r: &mut WgpuRasterizer| {
        submit_settled(r, FramePacket { restore_rasters: &[(tid, blank.clone())], ..build_pkt(scene, extent, view, &[], &[]) });
        canonical_pixels(r)
    };
    let clear = undo(&mut r);
    let mut wet_brush = default_brush(DefaultBrushPreset::HogFlat);
    wet_brush.second_brush = None;
    let wet_style = DabStyle::for_brush(&wet_brush, StrokeTool::Brush);
    assert!(wet_style.stamp_wet_mix());
    for stroke in 3..5 {
        let batch = |start, end, count| make_batch(tid, stroke, DabBatchKind::Persistent, start, end, 0, count, wet_style.clone(), extent);
        submit_ready(&mut r, build_pkt(scene, extent, view, &dabs, &[batch(true, false, dabs.len() as u32)])).unwrap();
        complete(&r);
        let live = canonical_pixels(&mut r);
        assert!(live != clear);
        crate::test_support::take_stamp_merges();
        submit_settled(&mut r, build_pkt(scene, extent, view, &[], &[batch(false, true, 0)]));
        let merges = crate::test_support::take_stamp_merges();
        assert_eq!(merges.len(), 36);
        assert!(merges.iter().all(|(_, _, dispatch)| *dispatch == [32, 16]), "wet stroke {stroke} merged {merges:?}");
        assert!(canonical_pixels(&mut r) == live, "wet stroke {stroke}: the merged pages must match the live ones");
        assert!(undo(&mut r) == clear, "wet stroke {stroke}: undo must clear every page it merged into");
    }
}

#[test]
fn m2_tip_reduced_qualification_parity_and_canonical_promotion() {
    let extent = [512, 512];
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();

    let side = 32u32;
    let smooth_tip_id = AssetId::from("test:m2-smooth-tip");
    let smooth_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 + 0.5;
            let y = (i / side) as f64 + 0.5;
            let dist = ((x - 16.0) / 14.0).hypot((y - 16.0) / 14.0);
            if dist >= 1.0 {
                0
            } else {
                let v = 0.5 * (1.0 + (std::f64::consts::PI * dist).cos());
                (v * 255.0).round() as u8
            }
        })
        .collect();
    r.prepare_asset(
        &smooth_tip_id,
        HostImage {
            width: side,
            height: side,
            stride: side,
            format: PixelFormat::R8Unorm,
            bytes: &smooth_bytes,
        },
    )
    .unwrap();

    let rim_tip_id = AssetId::from("test:m2-rim-tip");
    let rim_bytes = vec![255u8; (side * side) as usize];
    r.prepare_asset(
        &rim_tip_id,
        HostImage {
            width: side,
            height: side,
            stride: side,
            format: PixelFormat::R8Unorm,
            bytes: &rim_bytes,
        },
    )
    .unwrap();

    let grain_id = AssetId::from("test:m2-reduced-grain");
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

    let eval_ref_alpha = |style: &DabStyle, dabs: &[Dab], x: u32, y: u32| -> f64 {
        let world = [f64::from(x) + 0.5, f64::from(y) + 0.5];
        let g = style.grain.as_ref().map_or(1.0, |gr| {
            let raw = oracle_sample_r8(
                &grain_bytes,
                side,
                side,
                world[0] / f64::from(side),
                world[1] / f64::from(side),
                true,
            );
            oracle_adjust_grain(raw, f64::from(gr.brightness), f64::from(gr.contrast), gr.invert)
        });
        let rule = style.rendering.accumulation;
        let mut s = 0.0_f64;
        for dab in dabs {
            let tip = oracle_bitmap_tip(world, dab, &smooth_bytes, side);
            if tip <= 0.0 {
                continue;
            }
            let m = match style.grain.as_ref() {
                Some(gr) if gr.placement == GrainPlacement::CanvasFixed => {
                    gr.mode.apply(tip, g, f64::from(dab.material[0]))
                }
                _ => tip,
            };
            let (ef, cap) = dab_flow_cap(rule, dab);
            let w = (f64::from(ef) * m).clamp(0.0, 1.0);
            s = match rule {
                BrushAccumulation::Flow => s + (1.0 - s) * w,
                BrushAccumulation::Uniform => {
                    let c = f64::from(cap);
                    if c <= s { s } else { (s + w * (c - s)).min(c) }
                }
                BrushAccumulation::Max | BrushAccumulation::Capped => s.max(w),
                BrushAccumulation::Gradual => s + w * (1.0 - s) * (1.0 - s),
            };
        }
        if let Some(gr) = style.grain.as_ref()
            && gr.placement == GrainPlacement::PerStroke
            && s > 0.0
        {
            s = gr.mode.apply(s, g, f64::from(gr.depth));
        }
        (s * f64::from(style.opacity)).clamp(0.0, 1.0)
    };

    let mut sid = 100u64;
    let check_qualified = |r: &mut WgpuRasterizer,
                           sid: &mut u64,
                           style: DabStyle,
                           dabs: &[Dab],
                           expected_mode: StorageMode,
                           expected_pitch: u32,
                           label: &str| {
        *sid += 1;
        submit_ready(
            r,
            FramePacket {
                reset_layers: true,
                dabs,
                dab_batches: &[make_batch(tid, *sid, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        assert_eq!(
            r.stamp.active_storage_mode(),
            Some((expected_mode, Some(expected_pitch))),
            "{label}"
        );
        let live = canonical_pixels(r);
        submit_settled(
            r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, *sid, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let merged = canonical_pixels(r);
        assert_eq!(live, merged, "{label}: live != merged");
        let mut worst = 0.0_f64;
        for y in (160..352u32).step_by(7) {
            for x in (160..352u32).step_by(7) {
                let ref_a = eval_ref_alpha(&style, dabs, x, y);
                let got_a = f64::from(pixel_at(&merged, extent[0], x, y)[3]);
                worst = worst.max((got_a - ref_a).abs());
            }
        }
        assert!(worst <= 2.0 / 255.0 + 1e-4, "{label}: max alpha err {:.4}/255", worst * 255.0);
    };

    let mut base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    base_style.tip = BrushTip::Mask(smooth_tip_id.clone());

    let p4_dabs = [make_dab([256.0, 256.0], 112.0, [0.8, 0.2, 0.1, 1.0], 0.08, 0.5)];
    check_qualified(&mut r, &mut sid, base_style.clone(), &p4_dabs, StorageMode::ReducedSingle, 4, "ReducedSingle p4 Flow");

    let p2_dabs = [make_dab([256.0, 256.0], 48.0, [0.8, 0.2, 0.1, 1.0], 0.08, 0.5)];
    check_qualified(&mut r, &mut sid, base_style.clone(), &p2_dabs, StorageMode::ReducedSingle, 2, "ReducedSingle p2 Flow");

    let mut max_grain_style = base_style.clone();
    max_grain_style.rendering.accumulation = BrushAccumulation::Max;
    max_grain_style.grain = Some(BrushGrain {
        depth: 0.65,
        texture: Some(grain_id.clone()),
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        ..BrushGrain::paper(0.65)
    });
    let mut mg_dab = make_dab([256.0, 256.0], 112.0, [0.3, 0.5, 0.8, 1.0], 0.08, 0.5);
    mg_dab.material[0] = 0.65;
    check_qualified(&mut r, &mut sid, max_grain_style, &[mg_dab], StorageMode::ReducedSingle, 4, "ReducedSingle p4 Max+CanvasGrain");

    let mut anchor4_style = base_style.clone();
    anchor4_style.grain = Some(BrushGrain {
        depth: 0.5,
        texture: Some(grain_id.clone()),
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        ..BrushGrain::paper(0.5)
    });
    let a4_dabs: Vec<Dab> = (0..5)
        .map(|i| {
            let mut d = make_dab([240.0 + i as f32 * 8.0, 256.0], 128.0, [0.2, 0.6, 0.4, 1.0], 0.018, 0.5);
            d.material[0] = 0.5;
            d
        })
        .collect();
    check_qualified(&mut r, &mut sid, anchor4_style.clone(), &a4_dabs, StorageMode::ReducedAnchor4, 4, "ReducedAnchor4 p4 Flow 5-hit");

    let mut a4_uniform = anchor4_style.clone();
    a4_uniform.rendering.accumulation = BrushAccumulation::Uniform;
    let a4_u_dabs: Vec<Dab> = (0..5)
        .map(|i| {
            let mut d = make_dab([240.0 + i as f32 * 8.0, 256.0], 128.0, [0.2, 0.6, 0.4, 0.7], 0.025, 0.5);
            d.material[0] = 0.5;
            d
        })
        .collect();
    check_qualified(&mut r, &mut sid, a4_uniform, &a4_u_dabs, StorageMode::ReducedAnchor4, 4, "ReducedAnchor4 p4 Uniform 5-hit");

    sid += 1;
    let mut d_prom0 = make_dab([256.0, 256.0], 128.0, [0.2, 0.6, 0.4, 1.0], 0.03, 0.5);
    d_prom0.material[0] = 0.5;
    let mut d_prom1 = make_dab([264.0, 256.0], 24.0, [0.2, 0.6, 0.4, 1.0], 0.4, 0.5);
    d_prom1.material[0] = 0.5;
    let mut d_prom2 = make_dab([248.0, 256.0], 40.0, [0.9, 0.2, 0.1, 1.0], 0.3, 0.5);
    d_prom2.material[0] = 0.5;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[d_prom0],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 1, anchor4_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedAnchor4, Some(4))));
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[d_prom1],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Preview, false, false, 0, 1, anchor4_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedAnchor4, Some(4))));
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[d_prom1],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, false, 0, 1, anchor4_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::Scalar, None)));
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[d_prom2],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, false, 0, 1, anchor4_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ColorSdr, None)));
    let live_prom = canonical_pixels(&mut r);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, true, 0, 0, anchor4_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let merged_prom = canonical_pixels(&mut r);
    assert_eq!(live_prom, merged_prom, "Mid-stroke promotion: live != merged");
    let prom_all = [d_prom0, d_prom1, d_prom2];
    for (x, y) in [(256u32, 256u32), (264, 256), (248, 256), (210, 256)] {
        let ref_a = eval_ref_alpha(&anchor4_style, &prom_all, x, y);
        let got_a = f64::from(pixel_at(&merged_prom, extent[0], x, y)[3]);
        assert!((got_a - ref_a).abs() <= 2.5 / 255.0, "promoted err at ({x},{y})");
    }

    let disqualifiers: Vec<(&str, DabStyle, Vec<Dab>)> = vec![
        ("analytic", stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal), p4_dabs.to_vec()),
        ("nonzero_rim", { let mut s = base_style.clone(); s.tip = BrushTip::Mask(rim_tip_id); s }, p4_dabs.to_vec()),
        ("gradual", { let mut s = base_style.clone(); s.rendering.accumulation = BrushAccumulation::Gradual; s }, p4_dabs.to_vec()),
        ("no_aa", { let mut s = base_style.clone(); s.rendering.anti_aliasing = false; s }, p4_dabs.to_vec()),
        ("threshold", { let mut s = base_style.clone(); s.rendering.alpha_threshold = 0.2; s }, p4_dabs.to_vec()),
        ("wet_edge", { let mut s = base_style.clone(); s.rendering.wet_edge = 0.3; s }, p4_dabs.to_vec()),
        ("moving_grain", {
            let mut s = base_style.clone();
            s.grain = Some(BrushGrain { depth: 0.5, texture: Some(grain_id.clone()), placement: GrainPlacement::Moving, mode: GrainBlendMode::Multiply, ..BrushGrain::paper(0.5) });
            s
        }, a4_dabs[..1].to_vec()),
        ("canvas_height", {
            let mut s = base_style.clone();
            s.grain = Some(BrushGrain { depth: 0.5, texture: Some(grain_id.clone()), placement: GrainPlacement::CanvasFixed, mode: GrainBlendMode::Height, ..BrushGrain::paper(0.5) });
            s
        }, a4_dabs[..1].to_vec()),
        ("per_stroke_overlay", {
            let mut s = base_style.clone();
            s.grain = Some(BrushGrain { depth: 0.5, texture: Some(grain_id.clone()), placement: GrainPlacement::PerStroke, mode: GrainBlendMode::Overlay, ..BrushGrain::paper(0.5) });
            s
        }, p4_dabs.to_vec()),
        ("mapped_depth", anchor4_style.clone(), {
            let mut d = a4_dabs[0];
            d.material[0] = 0.25;
            vec![a4_dabs[0], d]
        }),
        ("varying_uniform_cap", {
            let mut s = anchor4_style.clone();
            s.rendering.accumulation = BrushAccumulation::Uniform;
            s
        }, {
            let mut d0 = a4_dabs[0];
            d0.color_rgba_linear[3] = 0.5;
            let mut d1 = a4_dabs[0];
            d1.color_rgba_linear[3] = 0.8;
            vec![d0, d1]
        }),
        ("canvas_border", base_style.clone(), vec![make_dab([40.0, 256.0], 112.0, [0.8, 0.2, 0.1, 1.0], 0.08, 0.5)]),
        ("stationary_overlap", base_style.clone(), vec![make_dab([256.0, 256.0], 112.0, [0.8, 0.2, 0.1, 1.0], 0.8, 0.5); 20]),
    ];
    for (label, style, dabs) in disqualifiers {
        sid += 1;
        submit_ready(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style, extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        let (mode, pitch) = r.stamp.active_storage_mode().expect(label);
        assert!(!mode.is_reduced() && pitch.is_none(), "{label} unexpectedly stayed reduced: {mode:?} {pitch:?}");
    }
}

#[test]
fn back_to_back_stroke_after_pen_up_and_undo_bounds_merge_chunks() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    const { assert!(MERGE_CHUNK_PAGES <= crate::native_tiles::MAX_BATCH_TILES); }
    let extent = [2048u32, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let view = crate::test_support::view(extent);
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    let make_engine = || {
        let mut doc = doc_with_color(extent, color);
        let owner = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(owner);
        doc.working.target = Some(tid);
        let (input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, view, view_xform).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        (input, engine)
    };

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_input()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let pen = |seq: u64, ts: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: 0,
        phase,
        tool: ToolKind::Pen,
        surface_position: Point { x, y },
        pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: SampleFlags::PRIMARY,
    };

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 320.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.color_rgba_linear = [0.7, 0.15, 0.1, 1.0];

    let mut brush2 = brush.clone();
    brush2.diameter = 120.0;
    brush2.color_rgba_linear = [0.1, 0.25, 0.8, 1.0];

    let stroke1: Vec<PenEvent> = (0..=8)
        .map(|i| {
            let phase = match i {
                0 => PenPhase::Down,
                8 => PenPhase::Up,
                _ => PenPhase::Move,
            };
            let x = 160.0 + (i as f32 / 8.0) * 1720.0;
            let y = if i % 2 == 0 { 260.0 } else { 760.0 };
            pen((i + 1) as u64, (i as u64 + 1) * 10_000_000, phase, x, y)
        })
        .collect();
    let stroke2: Vec<PenEvent> = [
        pen(20, 110_000_000, PenPhase::Down, 400.0, 512.0),
        pen(21, 120_000_000, PenPhase::Move, 900.0, 512.0),
        pen(22, 130_000_000, PenPhase::Up, 900.0, 512.0),
    ]
    .to_vec();

    let (mut ref_in, mut ref_engine) = make_engine();
    ref_engine.set_brush(brush.clone()).unwrap();
    settle(&mut ref_engine);
    for &ev in &stroke1 {
        ref_in.push(ev).unwrap();
        while ref_engine.has_pending_input() {
            ref_engine.render_frame_at(ev.timestamp_ns).unwrap();
            ref_engine.backend_mut().wait_idle().unwrap();
        }
    }
    settle(&mut ref_engine);
    ref_engine.set_brush(brush2.clone()).unwrap();
    for &ev in &stroke2 {
        ref_in.push(ev).unwrap();
        while ref_engine.has_pending_input() {
            ref_engine.render_frame_at(ev.timestamp_ns).unwrap();
            ref_engine.backend_mut().wait_idle().unwrap();
        }
    }
    settle(&mut ref_engine);
    let expected_both = canonical_pixels(ref_engine.backend_mut());

    let (mut input, mut engine) = make_engine();
    engine.set_brush(brush.clone()).unwrap();
    settle(&mut engine);
    for &ev in &stroke1 {
        input.push(ev).unwrap();
        while engine.has_pending_input() {
            engine.render_frame_at(ev.timestamp_ns).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(engine.backend().stamp.merge_pending());
    let total_pages = engine.backend().stamp.merging.as_ref().unwrap().pages.len();
    assert!(total_pages > MERGE_CHUNK_PAGES, "expected > {MERGE_CHUNK_PAGES} pages, got {total_pages}");
    let mut prev_next = engine.backend().stamp.merging.as_ref().unwrap().next_page;
    assert!(prev_next <= MERGE_CHUNK_PAGES);

    engine.set_brush(brush2.clone()).unwrap();
    for &ev in &stroke2 {
        input.push(ev).unwrap();
    }
    let mut merge_ticks = 0usize;
    let deadline = Instant::now() + Duration::from_secs(20);
    while engine.has_pending_input() || engine.backend().stamp.merge_pending() || engine.backend().has_pending_submission() {
        assert!(Instant::now() < deadline);
        let merging_before = engine.backend().stamp.merge_pending();
        engine.render_frame_at(140_000_000).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        if merging_before {
            merge_ticks += 1;
            if let Some(m) = engine.backend().stamp.merging.as_ref() {
                assert!(m.next_page - prev_next <= MERGE_CHUNK_PAGES);
                prev_next = m.next_page;
            }
        }
    }
    assert!(merge_ticks >= 1);
    settle(&mut engine);
    let actual_both = canonical_pixels(engine.backend_mut());
    let diff = crate::test_support::max_error(&actual_both, &expected_both);
    assert!(
        diff < 1e-4,
        "back-to-back stroke differed from settled reference by {diff} (ref_strokes={}, actual_strokes={})",
        ref_engine.metrics().committed_strokes,
        engine.metrics().committed_strokes,
    );

    let (mut u_in, mut u_engine) = make_engine();
    u_engine.set_brush(brush).unwrap();
    settle(&mut u_engine);
    let blank_display = u_engine.backend_mut().readback_srgb_rgba8().unwrap();
    for &ev in &stroke1 {
        u_in.push(ev).unwrap();
        while u_engine.has_pending_input() {
            u_engine.render_frame_at(ev.timestamp_ns).unwrap();
            u_engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(u_engine.backend().stamp.merge_pending());
    let s1_id = u_engine.stamp_display_chain().1.unwrap();
    u_engine.set_stamp_display(layer_render::StampDisplay {
        hidden: Some(s1_id),
    });
    u_engine.render_frame().unwrap();
    u_engine.backend_mut().wait_idle().unwrap();
    assert_eq!(u_engine.backend_mut().readback_srgb_rgba8().unwrap(), blank_display);
    settle(&mut u_engine);
    assert_eq!(u_engine.backend_mut().readback_srgb_rgba8().unwrap(), blank_display);
    u_engine.set_stamp_display(layer_render::StampDisplay::default());
    u_engine.render_frame().unwrap();
    u_engine.backend_mut().wait_idle().unwrap();
    assert_ne!(u_engine.backend_mut().readback_srgb_rgba8().unwrap(), blank_display);
}

#[test]
fn tip_reduced_fused_display_matches_settled_near_slot_edges() {
    let extent = [512u32, 512];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let side = 64u32;
    let smooth_tip_id = AssetId::from("test:m2-fused-smooth-tip");
    let smooth_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = ((i % side) as f32 + 0.5) / side as f32 * 2.0 - 1.0;
            let y = ((i / side) as f32 + 0.5) / side as f32 * 2.0 - 1.0;
            let r2 = (x * x + y * y).min(1.0);
            let t = 1.0 - r2;
            ((t * t * t).clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect();
    let grain_id = AssetId::from("test:m2-fused-grain");
    let grain_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 / f64::from(side);
            let y = (i / side) as f64 / f64::from(side);
            let v = 0.5 + 0.4 * (std::f64::consts::TAU * x).sin() * (std::f64::consts::TAU * y).cos();
            (v.clamp(0.0, 1.0) * 255.0).round() as u8
        })
        .collect();

    let single_style = {
        let mut s = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Perceptual, BrushBlendMode::Normal);
        s.tip = BrushTip::Mask(smooth_tip_id.clone());
        s
    };
    let anchor_style = {
        let mut s = single_style.clone();
        s.grain = Some(BrushGrain {
            depth: 0.5,
            texture: Some(grain_id.clone()),
            placement: GrainPlacement::CanvasFixed,
            mode: GrainBlendMode::Multiply,
            scale: 1.0,
            ..BrushGrain::paper(0.5)
        });
        s
    };

    for (label, style, expected_mode, zoom) in [
        ("ReducedSingle-half", single_style.clone(), StorageMode::ReducedSingle, 0.5f32),
        ("ReducedSingle-quarter", single_style, StorageMode::ReducedSingle, 0.25f32),
        ("ReducedAnchor4-half", anchor_style.clone(), StorageMode::ReducedAnchor4, 0.5f32),
        ("ReducedAnchor4-quarter", anchor_style, StorageMode::ReducedAnchor4, 0.25f32),
    ] {
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        r.prepare_asset(
            &smooth_tip_id,
            HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &smooth_bytes },
        )
        .unwrap();
        r.prepare_asset(
            &grain_id,
            HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &grain_bytes },
        )
        .unwrap();
        let mut view = crate::test_support::view([
            (extent[0] as f32 * zoom) as u32,
            (extent[1] as f32 * zoom) as u32,
        ]);
        view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
        let mut dab = make_dab([192.0, 192.0], 128.0, [0.18, 0.55, 0.85, 1.0], 0.03, 0.5);
        dab.material[0] = 0.5;
        let dabs = [dab];
        submit_ready(
            &mut r,
            FramePacket {
                view,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        assert_eq!(r.stamp.active_storage_mode(), Some((expected_mode, Some(4))), "{label}");
        let live_rgba = r.readback_srgb_rgba8().unwrap();
        submit_settled(
            &mut r,
            FramePacket {
                view,
                dabs: &[],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let settled_rgba = r.readback_srgb_rgba8().unwrap();
        let max_diff = live_rgba
            .iter()
            .zip(settled_rgba.iter())
            .map(|(&a, &b)| a.abs_diff(b))
            .max()
            .unwrap_or(0);
        assert!(max_diff <= 1, "{label}: live fused reduced display differed from settled by {max_diff}");
    }
}

#[test]
fn navigator_shows_full_stamp_stroke_after_commit() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [1200u32, 900];
    let zoom = 0.73f32;
    let inv_zoom = 1.0 / zoom;
    let mut view = crate::test_support::view([980, 920]);
    view.document_to_surface = [zoom, 0.0, 0.0, zoom, 52.0, 131.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [inv_zoom, 0.0, 0.0, inv_zoom, -52.0 * inv_zoom, -131.0 * inv_zoom],
    };

    let mut doc = Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = BlendSpace::Perceptual;
    let working = doc.scene().order()[0];
    let tid = doc.scene().source_target(working).unwrap();
    doc.working.occurrence = Some(working);
    doc.working.target = Some(tid);

    let (mut input, consumer) = input_queue(256);
    let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, view, view_xform).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: true,
            use_platform_prediction: true,
            ..Default::default()
        })
        .unwrap();

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_input()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline);
            *ts += 16_000_000;
            engine.render_frame_at(*ts).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let mut ts = 100_000_000u64;
    settle(&mut engine, &mut ts);
    let mut seq = 1u64;
    let samples = 48usize;
    let brushes = [
        DefaultBrushPreset::Paintbrush,
        DefaultBrushPreset::Eraser,
        DefaultBrushPreset::Spray,
        DefaultBrushPreset::MultiplyGlaze,
        DefaultBrushPreset::Airbrush,
        DefaultBrushPreset::Marker,
        DefaultBrushPreset::DualTexture,
    ];
    let rows = brushes.len() as f32 + 1.0;
    for (index, preset) in brushes.into_iter().enumerate() {
        let mut brush = stamp_brush(preset);
        brush.diameter = 48.0;
        brush.color_rgba_linear = [0.02, 0.02, 0.02, 1.0];
        engine.set_brush(brush).unwrap();
        engine.set_tool(if preset == DefaultBrushPreset::Eraser {
            StrokeTool::Eraser
        } else {
            StrokeTool::Brush
        });
        settle(&mut engine, &mut ts);
        let row = if preset == DefaultBrushPreset::Eraser {
            900.0 / rows
        } else {
            900.0 * (index as f32 + 1.0) / rows
        };
        let mut last_pt = Point { x: 0.0, y: 0.0 };
        for i in 0..=samples {
            let t = i as f32 / samples as f32;
            let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
            let doc_x = 1200.0 * (0.08 + 0.84 * t);
            let doc_y = row + 40.0 * (t * std::f32::consts::TAU).sin();
            last_pt = Point { x: doc_x * zoom + 52.0, y: doc_y * zoom + 131.0 };
            ts += 12_000_000;
            input
                .push(PenEvent {
                    device_id: 1,
                    sequence: seq,
                    timestamp_ns: ts,
                    view_revision: 0,
                    phase,
                    tool: ToolKind::Pen,
                    surface_position: last_pt,
                    pressure: 0.15 + 0.85 * (t * std::f32::consts::PI).sin(),
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    flags: SampleFlags::PRIMARY,
                })
                .unwrap();
            seq += 1;
            let idle_frames = if i == 0 { 4 } else if i % 2 == 0 { 1 } else { 0 };
            while engine.has_pending_input() {
                engine.render_frame_at(ts).unwrap();
            }
            for _ in 0..idle_frames {
                ts += 8_000_000;
                engine.render_frame_at(ts).unwrap();
            }
        }
        ts += 12_000_000;
        input
            .push(PenEvent {
                device_id: 1,
                sequence: seq,
                timestamp_ns: ts,
                view_revision: 0,
                phase: PenPhase::Up,
                tool: ToolKind::Pen,
                surface_position: last_pt,
                pressure: 0.0,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        seq += 1;
        while engine.has_pending_input() {
            engine.render_frame_at(ts).unwrap();
        }
        settle(&mut engine, &mut ts);
    }
    assert!(!engine.backend().navigator.pending(), "navigator still pending after FrameDemand::Wait");

    let (nav_plan, nav_pixels) = navigator_snapshot_pixels(engine.backend()).expect("navigator snapshot");
    let cold_doc = engine.document().clone();
    let (_cold_in, cold_consumer) = input_queue(16);
    let cold_r = WgpuRasterizer::new_native_headless(cold_doc.composition().color).unwrap();
    let mut cold_engine = CanvasEngine::new(cold_r, cold_doc, cold_consumer, view, view_xform).unwrap();
    let mut cold_ts = 100_000_000u64;
    settle(&mut cold_engine, &mut cold_ts);
    let (cold_plan, cold_pixels) = navigator_snapshot_pixels(cold_engine.backend()).expect("cold navigator snapshot");
    assert_eq!(nav_plan, cold_plan);
    let max_err = crate::test_support::max_error(&nav_pixels, &cold_pixels);
    assert!(
        max_err < 1e-2,
        "navigator snapshot differed from cold navigator by {max_err}"
    );
}

#[test]
fn m2_review_reduced_gate_regressions() {
    let extent = [512, 512];
    let u8_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, u8_color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(u8_color).unwrap();

    let side = 32u32;
    let smooth_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 + 0.5;
            let y = (i / side) as f64 + 0.5;
            let dist = ((x - 16.0) / 14.0).hypot((y - 16.0) / 14.0);
            if dist >= 1.0 {
                0
            } else {
                (0.5 * (1.0 + (std::f64::consts::PI * dist).cos()) * 255.0).round() as u8
            }
        })
        .collect();
    let tip_id = AssetId::from("test:m2-review-smooth-tip");
    r.prepare_asset(
        &tip_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &smooth_bytes },
    )
    .unwrap();

    let grain_id = AssetId::from("test:m2-review-grain");
    let grain_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 / f64::from(side);
            let y = (i / side) as f64 / f64::from(side);
            ((0.5 + 0.4 * (std::f64::consts::TAU * x).sin() * (std::f64::consts::TAU * y).cos()) * 255.0).round() as u8
        })
        .collect();
    r.prepare_asset(
        &grain_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &grain_bytes },
    )
    .unwrap();

    let mut base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    base_style.tip = BrushTip::Mask(tip_id.clone());

    let commit_dab = make_dab([256.0, 256.0], 112.0, [0.4, 0.3, 0.2, 1.0], 0.04, 0.5);
    let prev_dab = make_dab([256.0, 256.0], 112.0, [0.4, 0.3, 0.2, 1.0], 0.04, 0.5);
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[commit_dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, base_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[prev_dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, base_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_preview_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));

    let two_previews = [prev_dab, prev_dab, prev_dab];
    let two_preview_batches = [
        make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, base_style.clone(), extent),
        make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, base_style.clone(), extent),
        make_batch(tid, 1, DabBatchKind::Preview, false, false, 2, 1, base_style.clone(), extent),
    ];
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &two_previews,
            dab_batches: &two_preview_batches,
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));
    assert_eq!(r.stamp.active_preview_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));

    let replace_tip_id = AssetId::from("test:m2-review-replace-tip");
    let mut replace_style = base_style.clone();
    replace_style.tip = BrushTip::Mask(replace_tip_id.clone());
    r.prepare_asset(
        &replace_tip_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &smooth_bytes },
    )
    .unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[commit_dab],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, replace_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));
    let solid_bytes = vec![255u8; (side * side) as usize];
    r.prepare_asset(
        &replace_tip_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &solid_bytes },
    )
    .unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[commit_dab],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, false, 0, 1, replace_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::Scalar, None)));

    r.prepare_asset(
        &replace_tip_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &smooth_bytes },
    )
    .unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[commit_dab],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, false, 0, 1, replace_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));
    r.prepare_asset(
        &replace_tip_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &smooth_bytes },
    )
    .unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[commit_dab],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, false, false, 0, 1, replace_style, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::Scalar, None)));

    let mut anchor4_style = base_style.clone();
    anchor4_style.grain = Some(BrushGrain {
        depth: 0.5,
        texture: Some(grain_id.clone()),
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        ..BrushGrain::paper(0.5)
    });
    let mut gd0 = make_dab([256.0, 256.0], 128.0, [0.2, 0.5, 0.7, 1.0], 0.02, 0.5);
    gd0.material[0] = 0.5;
    let mut gd1 = gd0;
    gd1.material[0] = 0.5 + 5e-7;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[gd0, gd1],
            dab_batches: &[make_batch(tid, 4, DabBatchKind::Persistent, true, false, 0, 2, anchor4_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(!r.stamp.active_storage_mode().unwrap().0.is_reduced());

    let mut uniform_anchor4 = anchor4_style;
    uniform_anchor4.rendering.accumulation = BrushAccumulation::Uniform;
    let mut uc0 = gd0;
    uc0.color_rgba_linear[3] = 0.5;
    let mut uc1 = uc0;
    uc1.color_rgba_linear[3] = 0.5 + 5e-7;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[uc0, uc1],
            dab_batches: &[make_batch(tid, 5, DabBatchKind::Persistent, true, false, 0, 2, uniform_anchor4, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(!r.stamp.active_storage_mode().unwrap().0.is_reduced());

    let large_extent = [2048, 2048];
    let large_doc = doc_with_color(large_extent, u8_color);
    let large_tid = target(&large_doc);
    let sharp_tip_id = AssetId::from("test:m2-review-sharp-interior");
    let mut sharp_bytes = vec![0u8; (side * side) as usize];
    for y in 2..side - 2 {
        for x in 2..side - 2 {
            sharp_bytes[(y * side + x) as usize] = 255;
        }
    }
    r.prepare_asset(
        &sharp_tip_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &sharp_bytes },
    )
    .unwrap();
    let mut sharp_style = base_style.clone();
    sharp_style.tip = BrushTip::Mask(sharp_tip_id);
    let many_high_mag = vec![make_dab([1024.0, 1024.0], 768.0, [0.4, 0.3, 0.2, 1.0], 0.015, 0.5); 12];
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &many_high_mag,
            dab_batches: &[make_batch(large_tid, 6, DabBatchKind::Persistent, true, false, 0, many_high_mag.len() as u32, sharp_style, large_extent)],
            ..packet(large_doc.scene(), large_extent)
        },
    )
    .unwrap();
    assert!(!r.stamp.active_storage_mode().unwrap().0.is_reduced());

    let hdr_pigment = [make_dab([256.0, 256.0], 112.0, [2.5, 0.3, 0.2, 1.0], 0.04, 0.5)];
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &hdr_pigment,
            dab_batches: &[make_batch(tid, 7, DabBatchKind::Persistent, true, false, 0, 1, base_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(!r.stamp.active_storage_mode().unwrap().0.is_reduced());

    let f32_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let f32_doc = doc_with_color(extent, f32_color);
    let f32_tid = target(&f32_doc);
    let mut r_f32 = WgpuRasterizer::new_native_headless(f32_color).unwrap();
    r_f32
        .prepare_asset(
            &tip_id,
            HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &smooth_bytes },
        )
        .unwrap();
    submit_ready(
        &mut r_f32,
        FramePacket {
            reset_layers: true,
            dabs: &[commit_dab],
            dab_batches: &[make_batch(f32_tid, 9, DabBatchKind::Persistent, true, false, 0, 1, base_style, extent)],
            ..packet(f32_doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(!r_f32.stamp.active_storage_mode().unwrap().0.is_reduced());
}

#[test]
fn m2_review_grain_and_moving_grain_regressions() {
    let extent = [256, 256];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();

    let zero_grain_id = AssetId::from("test:m2-review-zero-grain");
    r.prepare_asset(
        &zero_grain_id,
        HostImage { width: 16, height: 16, stride: 16, format: PixelFormat::R8Unorm, bytes: &[0u8; 256] },
    )
    .unwrap();

    let mut sid = 10u64;
    let run_stroke = |r: &mut WgpuRasterizer, sid: &mut u64, style: DabStyle, dabs: &[Dab]| -> Vec<[f32; 4]> {
        *sid += 1;
        submit_settled(
            r,
            FramePacket {
                reset_layers: true,
                dabs,
                dab_batches: &[make_batch(tid, *sid, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(r)
    };

    let mut burn_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    burn_style.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(zero_grain_id.clone()),
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Burn,
        ..BrushGrain::paper(1.0)
    });
    let mut solid_dab = make_dab([128.5, 128.5], 32.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
    solid_dab.material[0] = 1.0;
    let burn_end = run_stroke(&mut r, &mut sid, burn_style.clone(), &[solid_dab]);
    assert!((pixel_at(&burn_end, extent[0], 128, 128)[3] - 1.0).abs() < 1e-4);

    let mut dodge_near = burn_style.clone();
    dodge_near.grain.as_mut().unwrap().mode = GrainBlendMode::Dodge;
    dodge_near.grain.as_mut().unwrap().brightness = 1.0 - 2e-5;
    let tip_at = |value: f64| {
        let (mut low, mut high) = (0f64, 1f64);
        for _ in 0..50 {
            let rise = (low + high) * 0.5;
            if crate::test_support::round_fade(rise, 100.0) < value { low = rise } else { high = rise }
        }
        128.5 - 100.0 * (1.0 - low) as f32
    };
    let mut tiny_tip_dab = make_dab([tip_at(1e-5), 128.5], 100.0, [1.0, 1.0, 1.0, 1.0], 1.0, 0.0);
    tiny_tip_dab.material[0] = 1.0;
    let dodge_px = run_stroke(&mut r, &mut sid, dodge_near, &[tiny_tip_dab]);
    let dodge_a = pixel_at(&dodge_px, extent[0], 128, 128)[3];
    assert!((dodge_a - 0.5).abs() < 0.05, "expected continuous dodge near 0.5, got {dodge_a}");

    let mut burn_near = burn_style.clone();
    burn_near.grain.as_mut().unwrap().brightness = 2e-5;
    let mut high_tip_dab = make_dab([tip_at(1.0 - 1e-5), 128.5], 100.0, [1.0, 1.0, 1.0, 1.0], 1.0, 0.0);
    high_tip_dab.material[0] = 1.0;
    let burn_px = run_stroke(&mut r, &mut sid, burn_near, &[high_tip_dab]);
    let burn_a = pixel_at(&burn_px, extent[0], 128, 128)[3];
    assert!((burn_a - 0.5).abs() < 0.05, "expected continuous burn near 0.5, got {burn_a}");

    let mut hm_style = burn_style.clone();
    hm_style.grain.as_mut().unwrap().mode = GrainBlendMode::HardMix;
    hm_style.grain.as_mut().unwrap().brightness = 0.500001;
    let mut hm_dab = make_dab([tip_at(0.499996), 128.5], 100.0, [0.4, 0.5, 0.6, 1.0], 1.0, 0.0);
    hm_dab.material[0] = 1.0;
    let mut extra_color_dab = make_dab([220.0, 220.0], 8.0, [0.9, 0.1, 0.2, 1.0], 1.0, 1.0);
    extra_color_dab.material[0] = 1.0;
    let hm_scalar = run_stroke(&mut r, &mut sid, hm_style.clone(), &[hm_dab]);
    let hm_color = run_stroke(&mut r, &mut sid, hm_style.clone(), &[hm_dab, extra_color_dab]);
    assert_eq!(
        pixel_at(&hm_scalar, extent[0], 128, 128)[3],
        pixel_at(&hm_color, extent[0], 128, 128)[3],
        "Scalar and ColorSdr must agree on HardMix threshold"
    );
    assert!(pixel_at(&hm_scalar, extent[0], 128, 128)[3] < 1e-4);

    let mut cmp_style = hm_style;
    cmp_style.grain.as_mut().unwrap().mode = GrainBlendMode::Compare;
    let cmp_scalar = run_stroke(&mut r, &mut sid, cmp_style.clone(), &[hm_dab]);
    let cmp_color = run_stroke(&mut r, &mut sid, cmp_style, &[hm_dab, extra_color_dab]);
    assert_eq!(
        pixel_at(&cmp_scalar, extent[0], 128, 128)[3],
        pixel_at(&cmp_color, extent[0], 128, 128)[3],
        "Scalar and ColorSdr must agree on Compare threshold"
    );
    assert!(pixel_at(&cmp_scalar, extent[0], 128, 128)[3] < 1e-4);

    let asym_id = AssetId::from("test:m2-review-asym-grain");
    let asym_bytes: Vec<u8> = (0..64 * 64)
        .map(|i| if (i % 64) < 32 { 255u8 } else { 0u8 })
        .collect();
    r.prepare_asset(
        &asym_id,
        HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &asym_bytes },
    )
    .unwrap();
    let mut wrap_brush = layer_core::default_brush(layer_core::DefaultBrushPreset::Spray);
    wrap_brush.stabilization.strength = 0.0;
    wrap_brush.diameter = 48.0;
    wrap_brush.spacing = 0.5;
    wrap_brush.shape.count = 1;
    wrap_brush.shape.count_jitter = 0.0;
    wrap_brush.path.jitter_along = 0.0;
    wrap_brush.path.jitter_across = 0.0;
    wrap_brush.shape.follow_direction = 0.0;
    wrap_brush.shape.rotation_jitter = 0.0;
    let mut generator = layer_engine::DabGenerator::new(RgbSpace::Srgb);
    generator.reset_for_stroke(StrokeId(400), &wrap_brush);
    let mut gen_dabs = Vec::new();
    let mut px = 40.0_f32;
    let mut py = 128.0_f32;
    generator.append(layer_core::StrokePoint { position: Point { x: px, y: py }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 0 }, &wrap_brush, &mut gen_dabs);
    for (i, deg) in [359.9_f32, 0.1_f32].into_iter().enumerate() {
        let rad = deg.to_radians();
        px += rad.cos() * 40.0;
        py += rad.sin() * 40.0;
        generator.append(layer_core::StrokePoint { position: Point { x: px, y: py }, pressure: 1.0, tilt: [0.0; 2], twist: 0.0, elapsed_micros: (i as u32 + 1) * 10_000 }, &wrap_brush, &mut gen_dabs);
    }
    let d_before = gen_dabs[gen_dabs.len() - 2];
    let d_after = gen_dabs[gen_dabs.len() - 1];
    let mut moving_asym_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    moving_asym_style.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(asym_id),
        placement: GrainPlacement::Moving,
        mode: GrainBlendMode::Multiply,
        rotate_with_stroke: 0.5,
        ..BrushGrain::paper(1.0)
    });
    let mut da = make_dab([128.0, 128.0], 24.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
    da.material[0] = 1.0;
    da.previous_contact = d_before.previous_contact;
    let mut db = da;
    db.previous_contact = d_after.previous_contact;
    let img_a = run_stroke(&mut r, &mut sid, moving_asym_style.clone(), &[da]);
    let img_b = run_stroke(&mut r, &mut sid, moving_asym_style, &[db]);
    let mut wrap_diff = 0.0_f32;
    for y in 112..144u32 {
        for x in 112..144u32 {
            wrap_diff = wrap_diff.max((pixel_at(&img_a, extent[0], x, y)[3] - pixel_at(&img_b, extent[0], x, y)[3]).abs());
        }
    }
    assert!(wrap_diff < 0.05, "moving grain flipped across heading wrap: max diff={wrap_diff}");

    let checker2_id = AssetId::from("test:m2-review-checker2");
    let checker2_bytes: Vec<u8> = (0..64 * 64)
        .map(|i| {
            let x = (i % 64) / 2;
            let y = (i / 64) / 2;
            if ((x + y) & 1) == 0 { 255u8 } else { 0u8 }
        })
        .collect();
    r.prepare_asset(
        &checker2_id,
        HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &checker2_bytes },
    )
    .unwrap();
    let mut mip_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    mip_style.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(checker2_id),
        placement: GrainPlacement::Moving,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        scale_with_size: 1.0,
        ..BrushGrain::paper(1.0)
    });
    let mut quarter_dab = make_dab([128.0, 128.0], 25.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
    quarter_dab.material[0] = 1.0;
    quarter_dab.previous_contact[3] = 200.0;
    let mip_img = run_stroke(&mut r, &mut sid, mip_style.clone(), &[quarter_dab]);
    let mut min_a = 1.0_f32;
    let mut max_a = 0.0_f32;
    for y in 116..140u32 {
        for x in 116..140u32 {
            let a = pixel_at(&mip_img, extent[0], x, y)[3];
            min_a = min_a.min(a);
            max_a = max_a.max(a);
        }
    }
    assert!(
        max_a - min_a < 0.05 && (min_a - 0.5).abs() < 0.05,
        "quarter-size moving grain must sample mip 2 (~0.5), got [{min_a}, {max_a}]"
    );

    let preview_req = BrushStampRequest {
        style: mip_style,
        dabs: vec![quarter_dab],
        bounds: layer_core::Rect::around([Point { x: 96.0, y: 96.0 }, Point { x: 160.0, y: 160.0 }]),
        shape_strength: None,
        size: [64, 64],
        colored_ground: None,
        pad: false,
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while !r.request_brush_stamp(9001, &preview_req).unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let prev_img = loop {
        if let Some(res) = r.take_brush_stamp() {
            break res.unwrap();
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    };
    let mut p_min = 255u8;
    let mut p_max = 0u8;
    for y in 20..44usize {
        for x in 20..44usize {
            let v = prev_img.bytes[y * 64 + x];
            p_min = p_min.min(v);
            p_max = p_max.max(v);
        }
    }
    assert!(
        p_max.saturating_sub(p_min) <= 10 && p_min.abs_diff(128) <= 10,
        "preview moving grain must sample mip 2 (~128), got [{p_min}, {p_max}]"
    );

    let paper_tex = layer_core::paper::built_in_paper("rough").unwrap().texture.clone().unwrap();
    let paper_angle = 0.6_f64;
    let paper_scale = 300.0 / 25.4;
    let (ps, pc) = paper_angle.sin_cos();
    let paper_binding = layer_core::paper::PaperBinding {
        surface: Arc::new(layer_core::paper::PaperSurface {
            texture: paper_tex,
            mapping: layer_core::Affine64([paper_scale * pc, paper_scale * ps, -paper_scale * ps, paper_scale * pc, 19.0, 31.0]),
        }),
        target_offset: [41, 29],
    };
    r.prepare_paper_binding(&paper_binding, crate::startup::BRUSH).unwrap();
    let mut paper_fixed_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    paper_fixed_style.paper = Some(paper_binding);
    paper_fixed_style.grain = Some(BrushGrain {
        depth: 1.0,
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        ..BrushGrain::paper(1.0)
    });
    let mut paper_moving_style = paper_fixed_style.clone();
    paper_moving_style.grain.as_mut().unwrap().placement = GrainPlacement::Moving;
    paper_moving_style.grain.as_mut().unwrap().scale_with_size = 0.0;
    paper_moving_style.grain.as_mut().unwrap().rotate_with_stroke = 0.0;
    paper_moving_style.grain.as_mut().unwrap().tilt_size_compression = false;
    let mut origin_dab = make_dab([0.0, 0.0], 96.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
    origin_dab.material[0] = 1.0;
    let fixed_paper_px = run_stroke(&mut r, &mut sid, paper_fixed_style, &[origin_dab]);
    let moving_paper_px = run_stroke(&mut r, &mut sid, paper_moving_style, &[origin_dab]);
    let mut paper_diff = 0.0_f32;
    let mut paper_sum = 0.0_f64;
    for y in 4..48u32 {
        for x in 4..48u32 {
            let d = (pixel_at(&fixed_paper_px, extent[0], x, y)[3] - pixel_at(&moving_paper_px, extent[0], x, y)[3]).abs();
            paper_diff = paper_diff.max(d);
            paper_sum += f64::from(d);
        }
    }
    let paper_mean = paper_sum / (44.0 * 44.0);
    assert!(
        paper_diff < 1.0 / 255.0 && paper_mean < 1e-4,
        "rotated offset paper moving grain differed from canvas-fixed at origin dab: max={paper_diff} mean={paper_mean}"
    );

    let ramp_id = AssetId::from("test:m2-review-ramp256");
    let ramp_bytes: Vec<u8> = (0..256 * 256).map(|i| (i % 256) as u8).collect();
    r.prepare_asset(
        &ramp_id,
        HostImage { width: 256, height: 256, stride: 256, format: PixelFormat::R8Unorm, bytes: &ramp_bytes },
    )
    .unwrap();
    let mut jitter_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    jitter_style.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(ramp_id),
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        offset_jitter: true,
        ..BrushGrain::paper(1.0)
    });
    let mut j_min = 1.0_f32;
    let mut j_max = 0.0_f32;
    for _ in 0..8 {
        let px = run_stroke(&mut r, &mut sid, jitter_style.clone(), &[solid_dab]);
        let a = pixel_at(&px, extent[0], 128, 128)[3];
        j_min = j_min.min(a);
        j_max = j_max.max(a);
    }
    assert!(
        j_max - j_min > 0.4,
        "custom 256x256 offset_jitter must cover the grain period, got span {}",
        j_max - j_min
    );
}

#[test]
fn m2_recheck_gate_grain_and_preview_regressions() {
    let extent = [512, 512];
    let color = DocumentColor {
        space: RgbSpace::Srgb,
        depth: SampleDepth::U8,
    };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut sid = 9600u64;

    let side = 32u32;
    let gentle_id = AssetId::from("test:m2-recheck-gentle-tip");
    let gentle_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = i % side;
            let y = i / side;
            if x == 0 || y == 0 || x + 1 == side || y + 1 == side { 0 } else { 1 }
        })
        .collect();
    r.prepare_asset(
        &gentle_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &gentle_bytes },
    )
    .unwrap();
    let mut d3d_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    d3d_style.tip = BrushTip::Mask(gentle_id);
    let d3d_dabs = [
        make_dab([256.0, 256.0], 64.0, [0.4, 0.3, 0.2, 1.0], 1.0, 0.5),
        make_dab([256.0, 256.0], 64.0, [0.4, 0.3, 0.2, 1.0], 1.0, 0.5),
    ];
    sid += 1;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &d3d_dabs,
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 2, d3d_style, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(
        r.stamp.active_storage_mode(),
        Some((StorageMode::Scalar, None)),
        "D3D 1/510 filter rounding bound must reject a 2-hit full-flow batch"
    );

    let smooth_id = AssetId::from("test:m2-recheck-smooth-tip");
    let smooth_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 + 0.5;
            let y = (i / side) as f64 + 0.5;
            let dist = ((x - 16.0) / 14.0).hypot((y - 16.0) / 14.0);
            if dist >= 1.0 {
                0
            } else {
                (0.5 * (1.0 + (std::f64::consts::PI * dist).cos()) * 255.0).round() as u8
            }
        })
        .collect();
    r.prepare_asset(
        &smooth_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &smooth_bytes },
    )
    .unwrap();
    let lin_dab = make_dab([256.0, 256.0], 112.0, [0.0, 0.0, 0.0, 1.0], 0.08, 0.5);
    let mut lin_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    lin_style.tip = BrushTip::Mask(smooth_id.clone());
    sid += 1;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[lin_dab],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 1, lin_style, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));

    let mut perc_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Perceptual, BrushBlendMode::Normal);
    perc_style.tip = BrushTip::Mask(smooth_id.clone());
    sid += 1;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[lin_dab],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 1, perc_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(
        r.stamp.active_storage_mode(),
        Some((StorageMode::Scalar, None)),
        "Perceptual decode gain near white must reject coverage error exceeding BUDGET / 2.275"
    );

    let perc_small_dab = make_dab([256.0, 256.0], 112.0, [0.0, 0.0, 0.0, 1.0], 0.025, 0.5);
    sid += 1;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[perc_small_dab],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 1, perc_style, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(
        r.stamp.active_storage_mode(),
        Some((StorageMode::ReducedSingle, Some(4))),
        "Low-flow perceptual batch within gain-scaled budget still qualifies"
    );

    let shared_id = AssetId::from("test:m2-recheck-shared-tip-grain");
    let v1_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 + 0.5;
            let y = (i / side) as f64 + 0.5;
            let dist = ((x - 16.0) / 14.0).hypot((y - 16.0) / 14.0);
            if dist >= 1.0 { 0 } else { (0.5 * (1.0 + (std::f64::consts::PI * dist).cos()) * 255.0).round() as u8 }
        })
        .collect();
    let v2_bytes: Vec<u8> = (0..side * side)
        .map(|i| {
            let x = (i % side) as f64 + 0.5;
            let y = (i / side) as f64 + 0.5;
            let dist = ((x - 16.0) / 14.0).hypot((y - 16.0) / 14.0);
            if dist >= 1.0 { 0 } else { (0.5 * (1.0 + (std::f64::consts::PI * dist).cos()) * 24.0).round() as u8 }
        })
        .collect();
    r.prepare_asset(
        &shared_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &v1_bytes },
    )
    .unwrap();
    let mut shared_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    shared_style.tip = BrushTip::Mask(shared_id.clone());
    shared_style.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(shared_id.clone()),
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        ..BrushGrain::paper(1.0)
    });
    let mut d_left = make_dab([144.0, 144.0], 112.0, [0.3, 0.5, 0.8, 1.0], 0.08, 0.5);
    d_left.material[0] = 1.0;
    let mut d_right = make_dab([368.0, 144.0], 112.0, [0.3, 0.5, 0.8, 1.0], 0.08, 0.5);
    d_right.material[0] = 1.0;
    sid += 1;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[d_left],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 1, shared_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));
    r.prepare_asset(
        &shared_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &v2_bytes },
    )
    .unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[d_right],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, true, 0, 1, shared_style, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let shared_px = canonical_pixels(&mut r);
    let left_a = pixel_at(&shared_px, extent[0], 144, 144)[3];
    let right_a = pixel_at(&shared_px, extent[0], 368, 144)[3];
    assert!(
        left_a > 0.06 && right_a < 0.01,
        "promotion must bake original CanvasFixed grain view before switching: left={left_a}, right={right_a}"
    );

    let sep_grain_id = AssetId::from("test:m2-recheck-sep-grain");
    let g_hi = vec![240u8; (side * side) as usize];
    let g_lo = vec![20u8; (side * side) as usize];
    r.prepare_asset(
        &sep_grain_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &g_hi },
    )
    .unwrap();
    let mut sep_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    sep_style.tip = BrushTip::Mask(smooth_id);
    sep_style.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(sep_grain_id.clone()),
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        ..BrushGrain::paper(1.0)
    });
    sid += 1;
    submit_ready(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[d_left],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, false, 0, 1, sep_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.active_storage_mode(), Some((StorageMode::ReducedSingle, Some(4))));
    r.prepare_asset(
        &sep_grain_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &g_lo },
    )
    .unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[d_right],
            dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, false, true, 0, 1, sep_style, extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let sep_px = canonical_pixels(&mut r);
    let sep_left_a = pixel_at(&sep_px, extent[0], 144, 144)[3];
    let sep_right_a = pixel_at(&sep_px, extent[0], 368, 144)[3];
    assert!(
        sep_left_a > 0.06 && sep_right_a < 0.015,
        "replacing grain asset alone must promote reduced prefix with old grain: left={sep_left_a}, right={sep_right_a}"
    );

    let zero_grain_id = AssetId::from("test:m2-recheck-zero-grain");
    let zero_bytes = vec![0u8; (side * side) as usize];
    r.prepare_asset(
        &zero_grain_id,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &zero_bytes },
    )
    .unwrap();
    for mode in [GrainBlendMode::HardMix, GrainBlendMode::Compare] {
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.grain = Some(BrushGrain {
            depth: 1.0,
            texture: Some(zero_grain_id.clone()),
            placement: GrainPlacement::CanvasFixed,
            mode,
            scale: 1.0,
            brightness: 0.5,
            ..BrushGrain::paper(1.0)
        });
        let mut edge_dab = make_dab([128.4975, 128.5], 100.0, [0.9, 0.2, 0.1, 1.0], 1.0, 0.5001);
        edge_dab.material[0] = 1.0;
        let mut other_color = make_dab([384.0, 384.0], 20.0, [0.1, 0.8, 0.3, 1.0], 1.0, 0.5);
        other_color.material[0] = 1.0;

        sid += 1;
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[edge_dab],
                dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let scalar_px = canonical_pixels(&mut r);

        sid += 1;
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[edge_dab, other_color],
                dab_batches: &[make_batch(tid, sid, DabBatchKind::Persistent, true, true, 0, 2, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let color_px = canonical_pixels(&mut r);

        let mut max_diff = 0.0_f32;
        for y in 28..229u32 {
            for x in 28..229u32 {
                let d = (pixel_at(&scalar_px, extent[0], x, y)[3] - pixel_at(&color_px, extent[0], x, y)[3]).abs();
                max_diff = max_diff.max(d);
            }
        }
        assert_eq!(
            max_diff, 0.0,
            "{mode:?} Scalar vs ColorSdr disagreed at analytic edge boundary: max_diff={max_diff}"
        );
    }

    let checker_side = 64u32;
    let checker_id = AssetId::from("test:m2-recheck-checker64");
    let checker_bytes: Vec<u8> = (0..checker_side * checker_side)
        .map(|i| {
            let cx = (i % checker_side) / 4;
            let cy = (i / checker_side) / 4;
            if (cx + cy).is_multiple_of(2) { 255 } else { 0 }
        })
        .collect();
    r.prepare_asset(
        &checker_id,
        HostImage {
            width: checker_side,
            height: checker_side,
            stride: checker_side,
            format: PixelFormat::R8Unorm,
            bytes: &checker_bytes,
        },
    )
    .unwrap();
    let mut prev_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    prev_style.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(checker_id),
        placement: GrainPlacement::Moving,
        mode: GrainBlendMode::Multiply,
        scale: 1.0,
        scale_with_size: 1.0,
        ..BrushGrain::paper(1.0)
    });
    let mut prev_dab = make_dab([128.0, 128.0], 64.0, [1.0, 1.0, 1.0, 1.0], 1.0, 1.0);
    prev_dab.material[0] = 1.0;
    prev_dab.previous_contact = [0.0, 0.0, 0.0, 512.0];
    let req = BrushStampRequest {
        style: prev_style,
        dabs: vec![prev_dab],
        bounds: layer_core::Rect {
            min: layer_core::Point { x: 0.0, y: 0.0 },
            max: layer_core::Point { x: 256.0, y: 256.0 },
        },
        shape_strength: None,
        size: [64, 64],
        colored_ground: None,
        pad: false,
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while !r.request_brush_stamp(777, &req).unwrap() {
        assert!(std::time::Instant::now() < deadline, "preview stamp request timeout");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let img = loop {
        if let Some(res) = r.take_brush_stamp() {
            break res.unwrap();
        }
        assert!(std::time::Instant::now() < deadline, "preview stamp readback timeout");
        std::thread::sleep(std::time::Duration::from_millis(1));
    };
    let mut p_min = 255u8;
    let mut p_max = 0u8;
    for y in 24..40u32 {
        for x in 24..40u32 {
            let v = img.bytes[(y * 64 + x) as usize];
            p_min = p_min.min(v);
            p_max = p_max.max(v);
        }
    }
    assert!(
        p_max - p_min <= 16 && (112..=144).contains(&p_min) && (112..=144).contains(&p_max),
        "moving-grain preview mip LOD must scale by output pixel step: min={p_min} max={p_max}"
    );
}

#[test]
fn m3_two_deep_gpu_queue_live_composition_undo_cancel_and_zero_leaked_slots() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [2560u32, 1280];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let zoom = 0.45f32;
    let inv_zoom = 1.0 / zoom;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [inv_zoom, 0.0, 0.0, inv_zoom, 0.0, 0.0],
    };

    let make_engine = || {
        let mut doc = doc_with_color(extent, color);
        let owner = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(owner);
        doc.working.target = Some(tid);
        let (input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        (input, engine)
    };

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_input()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let pen = |seq: u64, ts: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: 0,
        phase,
        tool: ToolKind::Pen,
        surface_position: Point { x: x * zoom, y: y * zoom },
        pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: SampleFlags::PRIMARY,
    };

    let mut brush1 = default_brush(DefaultBrushPreset::Paintbrush);
    brush1.diameter = 512.0;
    brush1.stabilization.strength = 0.0;
    brush1.taper.mode = layer_core::TaperMode::Off;
    brush1.color_rgba_linear = [0.85, 0.1, 0.1, 1.0];

    let mut brush2 = brush1.clone();
    brush2.diameter = 256.0;
    brush2.color_rgba_linear = [0.1, 0.85, 0.1, 1.0];

    let stroke1: Vec<PenEvent> = (0..=8)
        .map(|i| {
            let phase = match i { 0 => PenPhase::Down, 8 => PenPhase::Up, _ => PenPhase::Move };
            let x = 260.0 + (i as f32 / 8.0) * 2040.0;
            let y = if i % 2 == 0 { 260.0 } else { 1020.0 };
            pen((i + 1) as u64, (i as u64 + 1) * 10_000_000, phase, x, y)
        })
        .collect();
    let stroke2: Vec<PenEvent> = vec![
        pen(20, 110_000_000, PenPhase::Down, 900.0, 640.0),
        pen(21, 120_000_000, PenPhase::Move, 1600.0, 640.0),
        pen(22, 130_000_000, PenPhase::Up, 1600.0, 640.0),
    ];

    let (mut ref_in, mut ref_engine) = make_engine();
    ref_engine.set_brush(brush1.clone()).unwrap();
    settle(&mut ref_engine);
    for &ev in &stroke1 {
        ref_in.push(ev).unwrap();
        while ref_engine.has_pending_input() {
            ref_engine.render_frame_at(ev.timestamp_ns).unwrap();
            ref_engine.backend_mut().wait_idle().unwrap();
        }
    }
    settle(&mut ref_engine);
    ref_engine.set_brush(brush2.clone()).unwrap();
    for &ev in &stroke2 {
        ref_in.push(ev).unwrap();
        while ref_engine.has_pending_input() {
            ref_engine.render_frame_at(ev.timestamp_ns).unwrap();
            ref_engine.backend_mut().wait_idle().unwrap();
        }
    }
    settle(&mut ref_engine);
    let expected_both = canonical_pixels(ref_engine.backend_mut());

    let (mut input, mut engine) = make_engine();
    engine.set_brush(brush1.clone()).unwrap();
    settle(&mut engine);
    for &ev in &stroke1 {
        input.push(ev).unwrap();
        while engine.has_pending_input() {
            engine.render_frame_at(ev.timestamp_ns).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(engine.backend().stamp.merge_pending());

    engine.set_brush(brush2.clone()).unwrap();
    for &ev in &stroke2 {
        input.push(ev).unwrap();
    }
    engine.render_frame_at(130_000_000).unwrap();
    engine.backend_mut().wait_idle().unwrap();
    assert!(engine.has_pending_input());
    assert!(!engine.backend().stamp.merge_pending());
    assert!(engine.has_pending_document_edits());

    settle(&mut engine);
    let actual_both = canonical_pixels(engine.backend_mut());
    assert_eq!(crate::test_support::max_error(&actual_both, &expected_both), 0.0);
    engine.backend_mut().stamp.reclaim_completed();
    for m in 0..StorageMode::COUNT {
        if let Some(pool) = &engine.backend().stamp.pools[m] {
            assert_eq!(pool.active_slots(), 0, "leaked slots in pool {m}");
        }
    }

    use layer_ui::{CommandId, Platform, PreferenceAction, PreferenceId, PreferenceValue, UiAction, UiSession};
    let make_session = || {
        let mut doc = doc_with_color(extent, color);
        let owner = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(owner);
        doc.working.target = Some(tid);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut s = UiSession::new(r, doc, [fit_view.width_px, fit_view.height_px], Platform::Gtk).unwrap();
        s.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::Feedback,
                value: PreferenceValue::Bool(false),
            },
        })
        .unwrap();
        s
    };
    let settle_session = |s: &mut UiSession<WgpuRasterizer>, clock: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            *clock += 16_000_000;
            s.frame(*clock, *clock).unwrap();
            s.renderer_mut().wait_idle().unwrap();
            let eng = s.engine();
            if eng.backend().artwork_frame.is_some()
                && !s.holding_input()
                && !eng.has_pending_input()
                && !eng.has_pending_document_edits()
                && !eng.raster_backing_pending()
                && !eng.backend().has_pending_submission()
                && !eng.backend().stamp.merge_pending()
                && !s.defers(&UiAction::Invoke { command: CommandId::Undo })
            {
                break;
            }
            assert!(Instant::now() < deadline);
        }
    };
    let send_doc_stroke = |s: &mut UiSession<WgpuRasterizer>, brush: &layer_core::BrushSnapshot, pts: &[(f32, f32)], clock: &mut u64, seq: &mut u64, step_each: bool| {
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: brush.diameter }).unwrap();
        s.dispatch(UiAction::SetBrushOpacity { value: brush.opacity }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: brush.color_rgba_linear }).unwrap();
        let [a, b, c, d, x0, y0] = s.camera().document_to_surface();
        let rev = s.camera().revision;
        for (i, &(px, py)) in pts.iter().enumerate() {
            let phase = if i == 0 {
                PenPhase::Down
            } else if i + 1 == pts.len() {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            *seq += 1;
            *clock += 10_000_000;
            s.pen(PenEvent {
                device_id: 1,
                sequence: *seq,
                timestamp_ns: *clock,
                view_revision: rev,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point { x: a * px + c * py + x0, y: b * px + d * py + y0 },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            });
            if step_each {
                let deadline = Instant::now() + Duration::from_secs(15);
                while s.engine().has_pending_input() {
                    s.frame(*clock, *clock).unwrap();
                    s.renderer_mut().wait_idle().unwrap();
                    assert!(Instant::now() < deadline);
                }
            }
        }
        if !step_each {
            s.frame(*clock, *clock).unwrap();
            s.renderer_mut().wait_idle().unwrap();
        }
    };

    let mut brush0 = brush1.clone();
    brush0.diameter = 180.0;
    brush0.color_rgba_linear = [0.95, 0.85, 0.05, 1.0];
    let mut brush_s2_half = brush2.clone();
    brush_s2_half.opacity = 0.5;
    brush_s2_half.color_rgba_linear = [0.05, 0.15, 0.95, 1.0];

    let pts_s0 = [(2000.0f32, 950.0f32), (2180.0, 950.0)];
    let pts_s1: Vec<(f32, f32)> = (0..=8)
        .map(|i| (180.0 + (i as f32 / 8.0) * 1400.0, if i % 2 == 0 { 220.0 } else { 960.0 }))
        .collect();
    let pts_s2 = [(1980.0f32, 950.0f32), (2200.0, 950.0)];

    let mut r_clock = 10_000_000u64;
    let mut r_seq = 0u64;
    let mut serial = make_session();
    settle_session(&mut serial, &mut r_clock);
    let serial_blank = canonical_pixels(serial.renderer_mut());
    send_doc_stroke(&mut serial, &brush0, &pts_s0, &mut r_clock, &mut r_seq, true);
    settle_session(&mut serial, &mut r_clock);
    let serial_s0 = canonical_pixels(serial.renderer_mut());
    let serial_s0_display = serial.renderer_mut().readback_srgb_rgba8().unwrap();
    send_doc_stroke(&mut serial, &brush1, &pts_s1, &mut r_clock, &mut r_seq, true);
    settle_session(&mut serial, &mut r_clock);
    let serial_s1 = canonical_pixels(serial.renderer_mut());
    let serial_s1_display = serial.renderer_mut().readback_srgb_rgba8().unwrap();
    send_doc_stroke(&mut serial, &brush_s2_half, &pts_s2, &mut r_clock, &mut r_seq, true);
    settle_session(&mut serial, &mut r_clock);
    let serial_s2 = canonical_pixels(serial.renderer_mut());

    let mut o_clock = 10_000_000u64;
    let mut o_seq = 0u64;
    let mut overlap = make_session();
    settle_session(&mut overlap, &mut o_clock);
    send_doc_stroke(&mut overlap, &brush0, &pts_s0, &mut o_clock, &mut o_seq, true);
    settle_session(&mut overlap, &mut o_clock);
    send_doc_stroke(&mut overlap, &brush1, &pts_s1, &mut o_clock, &mut o_seq, true);
    assert!(overlap.renderer_mut().stamp.merge_pending());

    overlap.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    assert!(overlap.command(CommandId::Redo).enabled);
    while overlap.renderer_mut().stamp.merge_pending() {
        o_clock += 16_000_000;
        overlap.frame(o_clock, o_clock).unwrap();
        overlap.renderer_mut().wait_idle().unwrap();
        assert_eq!(overlap.renderer_mut().readback_srgb_rgba8().unwrap(), serial_s0_display);
    }

    overlap.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    settle_session(&mut overlap, &mut o_clock);
    assert_eq!(overlap.engine().undo_len(), 0);
    assert_eq!(overlap.engine().redo_len(), 2);
    assert_eq!(crate::test_support::max_error(&canonical_pixels(overlap.renderer_mut()), &serial_blank), 0.0);

    let store_path = std::env::temp_dir().join(format!("capy-m3-dbl-undo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&store_path);
    let mut store = pollster::block_on(
        layer_core::package::session_store::SessionStore::open_with_cache(
            &store_path,
            crate::test_support::tile_read_cache(),
        ),
    )
    .unwrap();
    let cap = overlap.engine().capture_session(1).unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);
    pollster::block_on(store.make_durable(&cap.retained_tiles(), &cancel)).unwrap();
    pollster::block_on(store.checkpoint(
        &cap,
        layer_core::package::session::SessionMetadata { value: Default::default(), profiles: Vec::new() },
        &cancel,
    ))
    .unwrap();
    let restored = pollster::block_on(store.load(Default::default(), &cancel))
        .unwrap()
        .unwrap()
        .editor;
    let (_r_in, r_consumer) = input_queue(256);
    let r_backend = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r_engine = CanvasEngine::new(r_backend, restored.document().clone(), r_consumer, fit_view, view_xform).unwrap();
    r_engine.restore_editor(restored).unwrap();
    settle(&mut r_engine);
    assert_eq!(crate::test_support::max_error(&canonical_pixels(r_engine.backend_mut()), &serial_blank), 0.0);
    assert!(r_engine.redo().unwrap());
    settle(&mut r_engine);
    assert_eq!(crate::test_support::max_error(&canonical_pixels(r_engine.backend_mut()), &serial_s0), 0.0);
    assert!(r_engine.redo().unwrap());
    settle(&mut r_engine);
    assert_eq!(crate::test_support::max_error(&canonical_pixels(r_engine.backend_mut()), &serial_s1), 0.0);
    let _ = (serial_s1_display, serial_s2);

    overlap.renderer_mut().stamp.reclaim_completed();
    for m in 0..StorageMode::COUNT {
        if let Some(pool) = &overlap.renderer_mut().stamp.pools[m] {
            assert_eq!(pool.active_slots(), 0, "leaked slots after triple undo in pool {m}");
        }
    }
    let _ = std::fs::remove_dir_all(&store_path);
}

#[test]
fn m3_settle_pending_chains_native_capture_on_final_merge_chunk() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [2048u32, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let view = crate::test_support::view(extent);
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
    };

    let mut doc = doc_with_color(extent, color);
    let owner = doc.scene().order()[0];
    let tid = target(&doc);
    doc.working.occurrence = Some(owner);
    doc.working.target = Some(tid);
    let (mut input, consumer) = input_queue(64);
    let r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, view, view_xform).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 320.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    engine.set_brush(brush).unwrap();
    engine.render_frame().unwrap();
    engine.backend_mut().wait_idle().unwrap();

    for i in 0..=8usize {
        let phase = match i { 0 => PenPhase::Down, 8 => PenPhase::Up, _ => PenPhase::Move };
        input
            .push(PenEvent {
                device_id: 1,
                sequence: (i + 1) as u64,
                timestamp_ns: (i as u64 + 1) * 10_000_000,
                view_revision: 0,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point {
                    x: 160.0 + (i as f32 / 8.0) * 1720.0,
                    y: if i % 2 == 0 { 260.0 } else { 760.0 },
                },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        while engine.has_pending_input() {
            engine.render_frame_at((i as u64 + 1) * 10_000_000).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(engine.backend().stamp.merge_pending());

    let mut chained_capture = false;
    let deadline = Instant::now() + Duration::from_secs(15);
    while engine.backend().stamp.merge_pending() {
        assert!(Instant::now() < deadline);
        engine.backend_mut().poll_pending(view).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        if !engine.backend().stamp.merge_pending() {
            chained_capture = engine
                .backend()
                .settling
                .as_ref()
                .is_none_or(|pending| pending.capture.is_some());
        }
    }
    assert!(chained_capture, "final stamp merge tick must chain native capture without an extra idle tick");
}

#[test]
fn m3_blocker4_preflight_filters_off_canvas_dabs_and_classifies_promotion() {
    let extent = [1024u32, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, color);
    let doc_ref = doc_with_color(extent, color);
    let tid = target(&doc);
    let tid_ref = target(&doc_ref);

    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r_ref = WgpuRasterizer::new_native_headless(color).unwrap();

    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Perceptual, BrushBlendMode::Normal);
    style.diameter = 512.0;

    let red = [make_dab([280.0, 280.0], 140.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
    let blue = [make_dab([360.0, 280.0], 140.0, [0.1, 0.1, 0.9, 1.0], 1.0, 1.0)];

    let zoom = 0.45f32;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let full_view = crate::test_support::view(extent);

    submit_ready(
        &mut r,
        FramePacket {
            view: fit_view,
            dabs: &red,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert!(!r.stamp.active.as_ref().unwrap().committed_slots.is_empty());

    let off_canvas_tiny = make_dab([2000.0, 2000.0], 64.0, [0.9, 0.1, 0.1, 1.0], 1.0 / 65536.0, 1.0);
    let combined_dabs = [off_canvas_tiny, blue[0]];
    let combined_batches = [
        make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
        make_batch(tid, 1, DabBatchKind::Persistent, false, false, 1, 1, style.clone(), extent),
    ];
    let combined_packet = FramePacket {
        view: fit_view,
        dabs: &combined_dabs,
        dab_batches: &combined_batches,
        ..packet(doc.scene(), extent)
    };
    let reqs = r.stamp.packet_requirements(&r.device, &combined_packet, color.space, color.depth, false, |s, m| r.dispatched_accum_variants(s, m));
    assert!(reqs.modes[StorageMode::ColorSdr.index()]);
    assert!(!reqs.modes[StorageMode::ColorF32.index()]);
    assert!(reqs.promote);

    submit_ready(&mut r, combined_packet).unwrap();
    assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::ColorSdr);
    submit_settled(
        &mut r,
        FramePacket {
            view: fit_view,
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );

    submit_ready(
        &mut r_ref,
        FramePacket {
            view: full_view,
            dabs: &red,
            dab_batches: &[make_batch(tid_ref, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc_ref.scene(), extent)
        },
    )
    .unwrap();
    submit_ready(
        &mut r_ref,
        FramePacket {
            view: full_view,
            dabs: &blue,
            dab_batches: &[make_batch(tid_ref, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc_ref.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r_ref,
        FramePacket {
            view: full_view,
            dabs: &[],
            dab_batches: &[make_batch(tid_ref, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc_ref.scene(), extent)
        },
    );
    assert_eq!(crate::test_support::max_error(&canonical_pixels(&mut r), &canonical_pixels(&mut r_ref)), 0.0);
}

#[test]
fn serialized_undo_undo_redo_layer_switch_and_clipped_s2_match_serial() {
    use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
    use layer_ui::{CommandId, Platform, PreferenceAction, PreferenceId, PreferenceValue, UiAction, UiSession};

    let extent = [2560u32, 1280];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let zoom = 0.45f32;
    let vp = [
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ];

    let make_session = || {
        use layer_core::authored::{Occurrence, OccurrenceContent, PaintSource, RecordChange};
        let mut doc = doc_with_color(extent, color);
        let paint2 = doc
            .artwork
            .paint
            .insert(
                layer_core::PortableId::random(),
                PaintSource {
                    domain: extent,
                    raster: Default::default(),
                    base: None,
                    operations: Arc::default(),
                },
            )
            .unwrap();
        let owner2 = doc
            .artwork
            .occurrences
            .insert(
                layer_core::PortableId::random(),
                Occurrence::new(OccurrenceContent::Paint(paint2), "Layer 2"),
            )
            .unwrap();
        let stack = doc.composition().result;
        doc.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, owner2);
        let edit = layer_core::Edit::Stack(RecordChange {
            handle: stack,
            id: doc.artwork.stacks.id(stack).unwrap(),
            value: doc.artwork.stacks.get(stack).cloned(),
        });
        doc.apply(edit).unwrap();
        let owner1 = doc.scene().order()[1];
        doc.working.occurrence = Some(owner1);
        doc.working.target = doc.scene().source_target(owner1);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut s = Box::new(UiSession::new(r, doc, vp, Platform::Gtk).unwrap());
        s.dispatch(UiAction::Preferences {
            action: PreferenceAction::Edit {
                id: PreferenceId::Feedback,
                value: PreferenceValue::Bool(false),
            },
        })
        .unwrap();
        (s, owner1, owner2)
    };
    let settle_session = |s: &mut UiSession<WgpuRasterizer>, clock: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            *clock += 16_000_000;
            s.frame(*clock, *clock).unwrap();
            s.renderer_mut().wait_idle().unwrap();
            let eng = s.engine();
            if eng.backend().artwork_frame.is_some()
                && !s.holding_input()
                && !eng.has_pending_input()
                && !eng.has_pending_document_edits()
                && !eng.raster_backing_pending()
                && !eng.backend().has_pending_submission()
                && !eng.backend().stamp.merge_pending()
                && !s.defers(&UiAction::Invoke { command: CommandId::Undo })
            {
                break;
            }
            assert!(Instant::now() < deadline);
        }
    };
    let send_stroke = |s: &mut UiSession<WgpuRasterizer>, brush: &layer_core::BrushSnapshot, pts: &[(f32, f32)], clock: &mut u64, seq: &mut u64, step_each: bool| {
        s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        s.dispatch(UiAction::SetBrushSize { value: brush.diameter }).unwrap();
        s.dispatch(UiAction::SetBrushOpacity { value: brush.opacity }).unwrap();
        s.dispatch(UiAction::SetColor { rgba: brush.color_rgba_linear }).unwrap();
        let [a, b, c, d, x0, y0] = s.camera().document_to_surface();
        let rev = s.camera().revision;
        for (i, &(px, py)) in pts.iter().enumerate() {
            let phase = if i == 0 {
                PenPhase::Down
            } else if i + 1 == pts.len() {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            *seq += 1;
            *clock += 10_000_000;
            s.pen(PenEvent {
                device_id: 1,
                sequence: *seq,
                timestamp_ns: *clock,
                view_revision: rev,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point { x: a * px + c * py + x0, y: b * px + d * py + y0 },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            });
            if step_each {
                let deadline = Instant::now() + Duration::from_secs(15);
                while s.engine().has_pending_input() {
                    s.frame(*clock, *clock).unwrap();
                    s.renderer_mut().wait_idle().unwrap();
                    assert!(Instant::now() < deadline);
                }
            }
        }
        if !step_each {
            s.frame(*clock, *clock).unwrap();
            s.renderer_mut().wait_idle().unwrap();
        }
    };

    let mut brush1 = default_brush(DefaultBrushPreset::Paintbrush);
    brush1.diameter = 512.0;
    brush1.stabilization.strength = 0.0;
    brush1.taper.mode = layer_core::TaperMode::Off;
    brush1.color_rgba_linear = [0.85, 0.1, 0.1, 1.0];
    let mut brush2 = brush1.clone();
    brush2.diameter = 256.0;
    brush2.color_rgba_linear = [0.1, 0.85, 0.1, 1.0];
    let mut brush3 = brush2.clone();
    brush3.color_rgba_linear = [0.1, 0.1, 0.85, 1.0];

    let pts1: Vec<(f32, f32)> = (0..=8)
        .map(|i| (260.0 + (i as f32 / 8.0) * 2040.0, if i % 2 == 0 { 260.0 } else { 1020.0 }))
        .collect();
    let pts2 = [(900.0f32, 640.0f32), (1600.0, 640.0)];
    let pts3 = [(500.0f32, 500.0f32), (800.0, 500.0)];
    let pts_off_canvas = [(-600.0f32, -600.0f32), (-520.0, -520.0)];

    let mut r_clock = 10_000_000u64;
    let mut r_seq = 0u64;
    let (mut ref_s, _, ref_l2) = make_session();
    settle_session(&mut ref_s, &mut r_clock);
    send_stroke(&mut ref_s, &brush1, &pts1, &mut r_clock, &mut r_seq, true);
    settle_session(&mut ref_s, &mut r_clock);
    let expected_s1 = canonical_pixels(ref_s.renderer_mut());
    let expected_s1_display = ref_s.renderer_mut().readback_srgb_rgba8().unwrap();

    {
        let mut a_clock = 10_000_000u64;
        let mut a_seq = 0u64;
        let (mut a_s, _, _) = make_session();
        settle_session(&mut a_s, &mut a_clock);
        send_stroke(&mut a_s, &brush1, &pts1, &mut a_clock, &mut a_seq, true);
        assert!(a_s.renderer_mut().stamp.merge_pending());

        a_s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        assert!(a_s.command(CommandId::Redo).enabled);
        a_s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
        a_clock += 16_000_000;
        a_s.frame(a_clock, a_clock).unwrap();
        a_s.renderer_mut().wait_idle().unwrap();
        assert_eq!(a_s.renderer_mut().readback_srgb_rgba8().unwrap(), expected_s1_display);

        settle_session(&mut a_s, &mut a_clock);
        assert_eq!(a_s.engine().undo_len(), 1);
        assert_eq!(a_s.engine().redo_len(), 0);
        assert_eq!(crate::test_support::max_error(&canonical_pixels(a_s.renderer_mut()), &expected_s1), 0.0);
        let _ = pts2;
    }

    ref_s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
    ref_s.dispatch(UiAction::SelectLayer { id: layer_ui::occurrence_token(ref_l2) }).unwrap();
    send_stroke(&mut ref_s, &brush3, &pts3, &mut r_clock, &mut r_seq, true);
    settle_session(&mut ref_s, &mut r_clock);
    let expected_layer_switch = canonical_pixels(ref_s.renderer_mut());
    let expected_ls_undo = ref_s.engine().undo_len();
    let expected_ls_redo = ref_s.engine().redo_len();
    drop(ref_s);

    {
        let mut b_clock = 10_000_000u64;
        let mut b_seq = 0u64;
        let (mut b_s, _, b_l2) = make_session();
        settle_session(&mut b_s, &mut b_clock);
        send_stroke(&mut b_s, &brush1, &pts1, &mut b_clock, &mut b_seq, true);
        assert!(b_s.renderer_mut().stamp.merge_pending());
        b_s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        b_s.dispatch(UiAction::SelectLayer { id: layer_ui::occurrence_token(b_l2) }).unwrap();
        send_stroke(&mut b_s, &brush3, &pts3, &mut b_clock, &mut b_seq, false);
        assert!(b_s.holding_input());
        assert!(!b_s.recovery_document().busy);
        assert!(b_s.capture_session().is_ok());
        settle_session(&mut b_s, &mut b_clock);
        assert_eq!(b_s.engine().undo_len(), expected_ls_undo);
        assert_eq!(b_s.engine().redo_len(), expected_ls_redo);
        assert_eq!(b_s.engine().document().working.occurrence, Some(b_l2));
        assert_eq!(crate::test_support::max_error(&canonical_pixels(b_s.renderer_mut()), &expected_layer_switch), 0.0);
    }

    {
        let mut c_clock = 10_000_000u64;
        let mut c_seq = 0u64;
        let (mut c_s, _, _) = make_session();
        settle_session(&mut c_s, &mut c_clock);
        send_stroke(&mut c_s, &brush1, &pts1, &mut c_clock, &mut c_seq, true);
        assert!(c_s.renderer_mut().stamp.merge_pending());
        send_stroke(&mut c_s, &brush2, &pts_off_canvas, &mut c_clock, &mut c_seq, false);
        settle_session(&mut c_s, &mut c_clock);
        assert_eq!(c_s.engine().undo_len(), 2);
        assert_eq!(crate::test_support::max_error(&canonical_pixels(c_s.renderer_mut()), &expected_s1), 0.0);
        c_s.renderer_mut().stamp.reclaim_completed();
        for m in 0..StorageMode::COUNT {
            if let Some(pool) = &c_s.renderer_mut().stamp.pools[m] {
                assert_eq!(pool.active_slots(), 0, "leaked slots after off-canvas S2 in pool {m}");
            }
        }
    }
}

#[test]
fn m3_blocker7_continuous_painting_checkpoints_succeed_and_restore_last_settled_state() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [2560u32, 1280];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let zoom = 0.45f32;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0],
    };

    let make_engine = || {
        let mut doc = doc_with_color(extent, color);
        let owner = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(owner);
        doc.working.target = Some(tid);
        let (input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                use_platform_prediction: false,
                ..Default::default()
            })
            .unwrap();
        (input, engine)
    };

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_input()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let pen = |seq: u64, ts: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: 0,
        phase,
        tool: ToolKind::Pen,
        surface_position: Point { x: x * zoom, y: y * zoom },
        pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: SampleFlags::PRIMARY,
    };

    let make_stroke = |base_seq: u64, base_ts: u64, y_off: f32| -> Vec<PenEvent> {
        (0..=8)
            .map(|i| {
                let phase = match i { 0 => PenPhase::Down, 8 => PenPhase::Up, _ => PenPhase::Move };
                let x = 260.0 + (i as f32 / 8.0) * 2040.0;
                let y = if i % 2 == 0 { 260.0 + y_off } else { 980.0 - y_off };
                pen(base_seq + i, base_ts + i * 10_000_000, phase, x, y)
            })
            .collect()
    };

    let mut base_brush = default_brush(DefaultBrushPreset::Paintbrush);
    base_brush.diameter = 512.0;
    base_brush.stabilization.strength = 0.0;
    base_brush.taper.mode = layer_core::TaperMode::Off;
    let colors = [
        [0.85, 0.1, 0.1, 1.0],
        [0.1, 0.85, 0.1, 1.0],
        [0.1, 0.2, 0.9, 1.0],
        [0.85, 0.7, 0.1, 1.0],
    ];
    let strokes: Vec<(layer_core::BrushSnapshot, Vec<PenEvent>)> = colors
        .into_iter()
        .enumerate()
        .map(|(idx, rgba)| {
            let mut b = base_brush.clone();
            b.color_rgba_linear = rgba;
            (
                b,
                make_stroke((idx as u64) * 20 + 1, (idx as u64 + 1) * 100_000_000, idx as f32 * 40.0),
            )
        })
        .collect();

    let (mut ref_in, mut ref_engine) = make_engine();
    settle(&mut ref_engine);
    let mut expected_snapshots = vec![canonical_pixels(ref_engine.backend_mut())];
    for (brush, events) in &strokes {
        ref_engine.set_brush(brush.clone()).unwrap();
        for &ev in events {
            ref_in.push(ev).unwrap();
            while ref_engine.has_pending_input() {
                ref_engine.render_frame_at(ev.timestamp_ns).unwrap();
                ref_engine.backend_mut().wait_idle().unwrap();
            }
        }
        settle(&mut ref_engine);
        expected_snapshots.push(canonical_pixels(ref_engine.backend_mut()));
    }

    let store_path = std::env::temp_dir().join(format!("capy-m3-blocker7-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&store_path);
    let mut store = pollster::block_on(
        layer_core::package::session_store::SessionStore::open_with_cache(
            &store_path,
            crate::test_support::tile_read_cache(),
        ),
    )
    .unwrap();
    let cancel = std::sync::atomic::AtomicBool::new(false);

    let verify_restore = |store: &mut layer_core::package::session_store::SessionStore, expected: &[[f32; 4]]| {
        let restored = pollster::block_on(store.load(Default::default(), &cancel))
            .unwrap()
            .unwrap()
            .editor;
        let (_r_in, r_consumer) = input_queue(256);
        let r_backend = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r_engine = CanvasEngine::new(r_backend, restored.document().clone(), r_consumer, fit_view, view_xform).unwrap();
        r_engine.restore_editor(restored).unwrap();
        assert!(!r_engine.raster_edit_pending());
        settle(&mut r_engine);
        assert_eq!(crate::test_support::max_error(&canonical_pixels(r_engine.backend_mut()), expected), 0.0);
    };

    let (mut live_in, mut live_engine) = make_engine();
    settle(&mut live_engine);
    let (mut last_rev, mut last_ckpt) = (live_engine.document().revision, live_engine.checkpoint());

    live_engine.set_brush(strokes[0].0.clone()).unwrap();
    for &ev in &strokes[0].1 {
        live_in.push(ev).unwrap();
        while live_engine.has_pending_input() {
            live_engine.render_frame_at(ev.timestamp_ns).unwrap();
            live_engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(live_engine.backend().stamp.merge_pending());

    for next_idx in 1..strokes.len() {
        live_engine.set_brush(strokes[next_idx].0.clone()).unwrap();
        for &ev in &strokes[next_idx].1 {
            live_in.push(ev).unwrap();
        }
        let ts = strokes[next_idx].1.last().unwrap().timestamp_ns;
        live_engine.render_frame_at(ts).unwrap();
        live_engine.backend_mut().wait_idle().unwrap();
        assert!(!live_engine.backend().stamp.merge_pending());
        assert!(live_engine.has_pending_input());
        assert!(live_engine.raster_edit_pending());
        assert!(live_engine.capture_artwork(next_idx as u64).is_err());
        assert!(!live_engine.session_capture_pending());

        let (rev, ckpt) = (live_engine.document().revision, live_engine.checkpoint());
        assert_eq!(rev, last_rev);
        assert_eq!(ckpt, last_ckpt);

        let cap = live_engine.capture_session(next_idx as u64).unwrap();
        pollster::block_on(store.make_durable(&cap.retained_tiles(), &cancel)).unwrap();
        pollster::block_on(store.checkpoint(
            &cap,
            layer_core::package::session::SessionMetadata { value: Default::default(), profiles: Vec::new() },
            &cancel,
        ))
        .unwrap();
        verify_restore(&mut store, &expected_snapshots[next_idx - 1]);

        let deadline = Instant::now() + Duration::from_secs(20);
        while live_engine.has_pending_input() {
            assert!(Instant::now() < deadline);
            live_engine.render_frame().unwrap();
            live_engine.backend_mut().wait_idle().unwrap();
        }
        let (next_rev, next_ckpt) = (live_engine.document().revision, live_engine.checkpoint());
        assert!(next_rev > last_rev && next_ckpt > last_ckpt);
        last_rev = next_rev;
        last_ckpt = next_ckpt;
    }

    assert!(live_engine.backend().stamp.merge_pending());
    let cap_mid = live_engine.capture_session(10).unwrap();
    pollster::block_on(store.make_durable(&cap_mid.retained_tiles(), &cancel)).unwrap();
    pollster::block_on(store.checkpoint(
        &cap_mid,
        layer_core::package::session::SessionMetadata { value: Default::default(), profiles: Vec::new() },
        &cancel,
    ))
    .unwrap();
    verify_restore(&mut store, &expected_snapshots[strokes.len() - 1]);

    settle(&mut live_engine);
    let cap_final = live_engine.capture_session(11).unwrap();
    pollster::block_on(store.make_durable(&cap_final.retained_tiles(), &cancel)).unwrap();
    pollster::block_on(store.checkpoint(
        &cap_final,
        layer_core::package::session::SessionMetadata { value: Default::default(), profiles: Vec::new() },
        &cancel,
    ))
    .unwrap();
    verify_restore(&mut store, &expected_snapshots[strokes.len()]);

    let _ = std::fs::remove_dir_all(&store_path);
}

#[test]
fn device_loss_cancels_merging_and_pending_publications_and_reclaims_all_slots() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [2560u32, 1280];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let zoom = 0.45f32;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0],
    };

    let mut doc = doc_with_color(extent, color);
    let owner = doc.scene().order()[0];
    let tid = target(&doc);
    doc.working.occurrence = Some(owner);
    doc.working.target = Some(tid);
    let (mut input, consumer) = input_queue(256);
    let r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 512.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    engine.set_brush(brush).unwrap();
    engine.render_frame().unwrap();
    engine.backend_mut().wait_idle().unwrap();

    for i in 0..=8usize {
        let phase = match i { 0 => PenPhase::Down, 8 => PenPhase::Up, _ => PenPhase::Move };
        let x = 260.0 + (i as f32 / 8.0) * 2040.0;
        let y = if i % 2 == 0 { 260.0 } else { 1020.0 };
        input
            .push(PenEvent {
                device_id: 1,
                sequence: (i + 1) as u64,
                timestamp_ns: (i as u64 + 1) * 10_000_000,
                view_revision: 0,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point { x: x * zoom, y: y * zoom },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        while engine.has_pending_input() {
            engine.render_frame_at((i as u64 + 1) * 10_000_000).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(engine.backend().stamp.merge_pending());
    let cp_before = engine.checkpoint();

    engine.backend().device.loss().report("Canvas GPU stopped (Unknown): blocker10".into());
    engine.backend_mut().poll_pending(fit_view).unwrap();
    assert!(engine.backend().device_lost);
    assert!(engine.poll_stamp_publication().unwrap());
    assert_eq!(engine.checkpoint(), cp_before);
    assert_eq!(engine.undo_len(), 0);
    assert_eq!(engine.redo_len(), 0);
    assert_eq!(engine.take_stamp_failures().len(), 1);
    for m in 0..StorageMode::COUNT {
        if let Some(pool) = &engine.backend().stamp.pools[m] {
            assert_eq!(pool.active_slots(), 0, "device loss left active slots in pool {m}");
        }
        if let Some(pool) = &engine.backend().stamp.preview_pools[m] {
            assert_eq!(pool.active_slots(), 0, "device loss left preview slots in pool {m}");
        }
    }
}

#[test]
fn m3_recheck_a_shared_tip_local_matches_rim_across_scalar_and_color_kernels() {
    let extent = [256u32, 256];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let full_view = crate::test_support::view(extent);
    let dab = make_dab([101.5, 100.5], 50.0, [0.8, 0.3, 0.2, 1.0], 1.0, 1.0);
    let second_color = make_dab([12.0, 12.0], 8.0, [0.1, 0.7, 0.4, 1.0], 1.0, 1.0);

    let run = |blend_mode: BrushBlendMode, dabs: &[Dab]| -> [f32; 4] {
        let doc = doc_with_color(extent, color);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, blend_mode);
        style.rendering.anti_aliasing = false;
        submit_settled(
            &mut r,
            FramePacket {
                view: full_view,
                dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        pixel_at(&canonical_pixels(&mut r), extent[0], 151, 100)
    };

    let px_scalar = run(BrushBlendMode::Normal, &[dab]);
    let px_color_fast = run(BrushBlendMode::Normal, &[dab, second_color]);
    let px_color_general = run(BrushBlendMode::Add, &[dab]);
    assert_eq!(px_scalar[3], 0.0);
    assert_eq!(px_color_fast[3], 0.0);
    assert_eq!(px_color_general[3], 0.0);
}

#[test]
fn addendum4_zero_copy_display_preview_combines_with_native_and_preserves_settled_names() {
    let extent = [2048u32, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let full_view = crate::test_support::view(extent);

    for (zoom, expected_shift) in [(0.45f32, 1u32), (0.20f32, 2u32)] {
        let surf_w = (extent[0] as f32 * zoom).round() as u32;
        let surf_h = (extent[1] as f32 * zoom).round() as u32;
        let mut fit_view = crate::test_support::view([surf_w, surf_h]);
        fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];

        for (rule, with_base) in [
            (BrushAccumulation::Max, false),
            (BrushAccumulation::Max, true),
            (BrushAccumulation::Flow, false),
            (BrushAccumulation::Flow, true),
        ] {
            let doc = doc_with_color(extent, color);
            let doc_ref = doc_with_color(extent, color);
            let tid = target(&doc);
            let tid_ref = target(&doc_ref);
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            let mut r_ref = WgpuRasterizer::new_native_headless(color).unwrap();

            let mut style = stamp_style(rule, 0.85, BlendSpace::Perceptual, BrushBlendMode::Normal);
            style.diameter = 512.0;

            if with_base {
                let base_dab = [make_dab([1024.0, 512.0], 900.0, [0.2, 0.55, 0.25, 1.0], 0.8, 0.8)];
                let base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Perceptual, BrushBlendMode::Normal);
                submit_settled(
                    &mut r,
                    FramePacket {
                        view: fit_view,
                        dabs: &base_dab,
                        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, base_style.clone(), extent)],
                        ..packet(doc.scene(), extent)
                    },
                );
                submit_settled(
                    &mut r_ref,
                    FramePacket {
                        view: full_view,
                        dabs: &base_dab,
                        dab_batches: &[make_batch(tid_ref, 1, DabBatchKind::Persistent, true, true, 0, 1, base_style, extent)],
                        ..packet(doc_ref.scene(), extent)
                    },
                );
            }

            let committed = [make_dab([380.0, 380.0], 180.0, [0.9, 0.15, 0.15, 1.0], 0.7, 0.7)];
            let preview_dabs = [
                make_dab([520.0, 380.0], 180.0, [0.9, 0.15, 0.15, 1.0], 0.7, 0.7),
                make_dab([1500.0, 700.0], 180.0, [0.9, 0.15, 0.15, 1.0], 0.7, 0.7),
            ];

            submit_ready(
                &mut r,
                FramePacket {
                    view: fit_view,
                    dabs: &committed,
                    dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            assert_eq!(r.stamp.active_display_preview_shift(), 0);
            let before_preview = r.readback_srgb_rgba8().unwrap();

            submit_ready(
                &mut r,
                FramePacket {
                    view: fit_view,
                    dabs: &preview_dabs,
                    dab_batches: &[make_batch(tid, 2, DabBatchKind::Preview, false, false, 0, 2, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            assert_eq!(r.stamp.active_display_preview_shift(), expected_shift);
            {
                let active = r.stamp.active.as_ref().unwrap();
                assert!(active.preview_slots.is_empty());
                assert!(!active.display_preview_slots.is_empty());
            }
            let with_preview = r.readback_srgb_rgba8().unwrap();
            let px_overlap = rgba8_at(&with_preview, extent[0], 520, 380);
            let px_only = rgba8_at(&with_preview, extent[0], 1500, 700);
            assert!(px_overlap[0] > 120 && px_overlap[3] > 100, "missing overlap preview: {px_overlap:?}");
            assert!(px_only[0] > 120 && px_only[3] > 100, "missing preview-only page: {px_only:?}");

            submit_ready(
                &mut r,
                FramePacket {
                    view: fit_view,
                    dabs: &[],
                    dab_batches: &[],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            assert_eq!(r.stamp.active_display_preview_shift(), 0);
            assert!(r.stamp.active.as_ref().unwrap().display_preview_slots.is_empty());
            let after_clear = r.readback_srgb_rgba8().unwrap();
            assert_eq!(after_clear, before_preview);

            let pre_merge_names = r.stamp.active.as_ref().unwrap().committed_page_names.clone();
            assert!(!pre_merge_names.is_empty());

            submit_settled(
                &mut r,
                FramePacket {
                    view: fit_view,
                    dabs: &[],
                    dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            );
            submit_settled(
                &mut r_ref,
                FramePacket {
                    view: full_view,
                    dabs: &committed,
                    dab_batches: &[make_batch(tid_ref, 2, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
                    ..packet(doc_ref.scene(), extent)
                },
            );
            assert_eq!(crate::test_support::max_error(&canonical_pixels(&mut r), &canonical_pixels(&mut r_ref)), 0.0);

            let layer = r.paint_layers.iter().find(|l| l.id == tid).unwrap();
            for (&coord, &expected_name) in &pre_merge_names {
                let page = layer.pages.iter().find(|p| p.coordinate == coord).unwrap();
                let actual = if page.active_secondary {
                    page.secondary.as_ref().unwrap().name()
                } else {
                    page.primary.name()
                };
                assert_eq!(actual, Some(expected_name.stamp()));
            }
            r.stamp.reclaim_completed();
            for (m, pool) in r.stamp.pools.iter().enumerate() {
                if let Some(pool) = pool {
                    assert_eq!(pool.active_slots(), 0, "leaked slots in pool {m}");
                }
            }
        }

        let doc = doc_with_color(extent, color);
        let doc_ref = doc_with_color(extent, color);
        let tid = target(&doc);
        let tid_ref = target(&doc_ref);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut r_ref = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Perceptual, BrushBlendMode::Normal);
        style.diameter = 512.0;

        let committed_rgb = [
            make_dab([400.0, 400.0], 180.0, [0.95, 0.1, 0.1, 1.0], 0.9, 1.0),
            make_dab([400.0, 760.0], 180.0, [0.1, 0.9, 0.1, 1.0], 0.9, 1.0),
        ];
        let preview_blue = [make_dab([400.0, 400.0], 180.0, [0.1, 0.15, 0.95, 1.0], 0.9, 1.0)];

        submit_ready(
            &mut r,
            FramePacket {
                view: fit_view,
                dabs: &committed_rgb,
                dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::ColorSdr);

        submit_ready(
            &mut r,
            FramePacket {
                view: fit_view,
                dabs: &preview_blue,
                dab_batches: &[make_batch(tid, 3, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        assert_eq!(r.stamp.active_display_preview_shift(), expected_shift);
        assert!(r.stamp.active.as_ref().unwrap().preview_slots.is_empty());
        assert!(!r.stamp.active.as_ref().unwrap().display_preview_slots.is_empty());

        let live = r.readback_srgb_rgba8().unwrap();
        let center_px = rgba8_at(&live, extent[0], 400, 400);
        assert!(
            center_px[2] > center_px[0].saturating_add(40) && center_px[3] > 200,
            "ColorSdr display preview must composite preview OVER committed: {center_px:?}"
        );

        submit_settled(
            &mut r,
            FramePacket {
                view: fit_view,
                dabs: &[],
                dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        submit_settled(
            &mut r_ref,
            FramePacket {
                view: full_view,
                dabs: &committed_rgb,
                dab_batches: &[make_batch(tid_ref, 3, DabBatchKind::Persistent, true, true, 0, 2, style, extent)],
                ..packet(doc_ref.scene(), extent)
            },
        );
        assert_eq!(crate::test_support::max_error(&canonical_pixels(&mut r), &canonical_pixels(&mut r_ref)), 0.0);
    }
}

#[test]
fn addendum5_prediction_never_mutates_committed_grain_binding() {
        let extent = [256, 256];
        let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let doc = doc_with_color(extent, color);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let grain_id = AssetId::from("test:addendum5-per-stroke-grain");
        let white = vec![255u8; 32 * 32];
        let black = vec![0u8; 32 * 32];
        r.prepare_asset(
            &grain_id,
            HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &white },
        )
        .unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.grain = Some(BrushGrain {
            depth: 1.0,
            texture: Some(grain_id.clone()),
            scale: 1.0,
            rotation_radians: 0.0,
            placement: GrainPlacement::PerStroke,
            invert: false,
            ..Default::default()
        });
        let committed = [make_dab([80.0, 80.0], 24.0, [0.9, 0.2, 0.2, 1.0], 1.0, 1.0)];
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &committed,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        complete(&r);
        assert_eq!(r.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);

        r.prepare_asset(
            &grain_id,
            HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &black },
        )
        .unwrap();
        let predicted = [make_dab([160.0, 80.0], 24.0, [0.9, 0.2, 0.2, 1.0], 1.0, 1.0)];
        submit_ready(
            &mut r,
            FramePacket {
                dabs: &predicted,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        complete(&r);

        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let settled = canonical_pixels(&mut r);
        let center = pixel_at(&settled, extent[0], 80, 80);
        assert!(center[3] > 0.99 && center[0] > 0.85, "committed dab must keep white grain: {center:?}");
        r.stamp.reclaim_completed();
        for (m, pool) in r.stamp.pools.iter().enumerate() {
            if let Some(pool) = pool {
                assert_eq!(pool.active_slots(), 0, "leaked slots in pool {m}");
            }
        }
    }

    #[test]
    fn prediction_uses_independent_pool_and_two_inflight_frames_keep_last_real_slot() {
        let extent = [1024, 1024];
        let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let zoom = 0.45f32;
        let mut fit_view = crate::test_support::view([
            (extent[0] as f32 * zoom).round() as u32,
            (extent[1] as f32 * zoom).round() as u32,
        ]);
        fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
        let full_view = crate::test_support::view(extent);

        for view in [fit_view, full_view] {
            let doc = doc_with_color(extent, color);
            let tid = target(&doc);
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            style.diameter = 512.0;

            let first = [make_dab([200.0, 200.0], 20.0, [0.85, 0.15, 0.15, 1.0], 0.5, 1.0)];
            submit_ready(
                &mut r,
                FramePacket {
                    view,
                    dabs: &first,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            complete(&r);
            let occupied = r.stamp.active.as_ref().unwrap().committed_slots.len() as u32;
            assert!(occupied > 0);
            let reserved = r.stamp.pools[StorageMode::Scalar.index()]
                .as_ref()
                .unwrap()
                .reserved_slots();
            r.stamp.pools[StorageMode::Scalar.index()]
                .as_mut()
                .unwrap()
                .set_max_slots(reserved + 16);

            let frame_a_dabs = [
                make_dab([200.0, 200.0], 20.0, [0.85, 0.15, 0.15, 1.0], 1.0, 1.0),
                make_dab([820.0, 820.0], 140.0, [0.85, 0.15, 0.15, 1.0], 1.0, 1.0),
            ];
            let frame_a_batches = [
                make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
                make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, style.clone(), extent),
            ];
            submit_ready(
                &mut r,
                FramePacket {
                    view,
                    dabs: &frame_a_dabs,
                    dab_batches: &frame_a_batches,
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            assert_eq!(
                r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().active_slots(),
                occupied,
            );

            let frame_b_dabs = [make_dab([672.0, 224.0], 20.0, [0.85, 0.15, 0.15, 1.0], 1.0, 1.0)];
            submit_ready(
                &mut r,
                FramePacket {
                    view,
                    dabs: &frame_b_dabs,
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            complete(&r);
            assert!(r.take_refused_stroke().is_none());

            r.stamp.preview_pools[StorageMode::Scalar.index()]
                .as_mut()
                .unwrap()
                .set_max_slots(0);
            let frame_c_dabs = [
                make_dab([200.0, 200.0], 20.0, [0.85, 0.15, 0.15, 1.0], 1.0, 1.0),
                make_dab([820.0, 820.0], 140.0, [0.85, 0.15, 0.15, 1.0], 1.0, 1.0),
            ];
            submit_ready(
                &mut r,
                FramePacket {
                    view,
                    dabs: &frame_c_dabs,
                    dab_batches: &[
                        make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent),
                        make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, style.clone(), extent),
                    ],
                    ..packet(doc.scene(), extent)
                },
            )
            .unwrap();
            complete(&r);
            assert!(r.take_refused_stroke().is_none());
            assert!(r.stamp.active.as_ref().unwrap().display_preview_slots.is_empty());
            assert!(r.stamp.active.as_ref().unwrap().preview_slots.is_empty());

            submit_settled(
                &mut r,
                FramePacket {
                    view,
                    dabs: &[],
                    dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                    ..packet(doc.scene(), extent)
                },
            );
            let settled = canonical_pixels(&mut r);
            assert!(pixel_at(&settled, extent[0], 200, 200)[3] > 0.99);
            assert!(pixel_at(&settled, extent[0], 672, 224)[3] > 0.99);
            assert_eq!(pixel_at(&settled, extent[0], 820, 820)[3], 0.0);
            r.stamp.reclaim_completed();
            for m in 0..StorageMode::COUNT {
                if let Some(pool) = &r.stamp.pools[m] {
                    assert_eq!(pool.active_slots(), 0, "leaked real slots in pool {m}");
                }
                if let Some(pool) = &r.stamp.preview_pools[m] {
                    assert_eq!(pool.active_slots(), 0, "leaked preview slots in pool {m}");
                }
            }
        }
    }

    #[test]
    fn prediction_isolation_rejects_promotion_and_mismatched_selection_and_protects_selection_buffer() {
        let extent = [1024, 1024];
        let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
        let zoom = 0.45f32;
        let mut fit_view = crate::test_support::view([
            (extent[0] as f32 * zoom).round() as u32,
            (extent[1] as f32 * zoom).round() as u32,
        ]);
        fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];

        let doc = doc_with_color(extent, color);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let selection_a = Arc::new(
            Selection::polygon(vec![
                Point { x: 64.0, y: 64.0 },
                Point { x: 960.0, y: 64.0 },
                Point { x: 960.0, y: 500.0 },
                Point { x: 64.0, y: 500.0 },
            ])
            .unwrap(),
        );
        let selection_b = Arc::new(
            Selection::polygon(vec![
                Point { x: 64.0, y: 520.0 },
                Point { x: 960.0, y: 520.0 },
                Point { x: 960.0, y: 960.0 },
                Point { x: 64.0, y: 960.0 },
            ])
            .unwrap(),
        );
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.diameter = 512.0;
        style.selection = Some(selection_a.clone());

        let dabs = [
            make_dab([200.0, 260.0], 140.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
            make_dab([760.0, 260.0], 140.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
        ];
        submit_ready(
            &mut r,
            FramePacket {
                view: fit_view,
                dabs: &dabs,
                dab_batches: &[
                    make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent),
                    make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, style.clone(), extent),
                ],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        complete(&r);
        assert_eq!(r.stamp.active_display_preview_shift(), 0);
        assert!(r.stamp.active.as_ref().unwrap().display_preview_slots.is_empty());
        let live = r.readback_srgb_rgba8().unwrap();
        let tip_px = rgba8_at(&live, extent[0], 760, 260);
        assert!(tip_px[0] > 180 && tip_px[3] > 200);
        assert_eq!(rgba8_at(&live, extent[0], 760, 620)[3], 0);

        let before_sel_buf = r.selection_clip.buffer.clone().unwrap();
        let mut bad_sel_style = style.clone();
        bad_sel_style.selection = Some(selection_b.clone());
        let bad_preview_dabs = [make_dab([760.0, 720.0], 120.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
        submit_ready(
            &mut r,
            FramePacket {
                view: fit_view,
                dabs: &bad_preview_dabs,
                dab_batches: &[
                    make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, bad_sel_style.clone(), extent),
                    make_batch(tid, 99, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent),
                ],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
        complete(&r);
        assert_eq!(r.selection_clip.buffer.as_ref().unwrap(), &before_sel_buf);
        assert!(r.stamp.active.as_ref().unwrap().preview_slots.is_empty());

        let mut encoder = submission::CommandEncoder::new(&r.device, &Default::default());
        r.selection_clip.prepare(&r.device, &mut encoder, extent, &selection_b).unwrap();
        drop(encoder);
        assert_ne!(r.selection_clip.buffer.as_ref().unwrap(), &before_sel_buf);

        submit_settled(
            &mut r,
            FramePacket {
                view: fit_view,
                dabs: &[],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let settled = canonical_pixels(&mut r);
        assert!(pixel_at(&settled, extent[0], 200, 260)[3] > 0.9);
        assert_eq!(pixel_at(&settled, extent[0], 200, 720)[3], 0.0);

        let doc2 = doc_with_color(extent, color);
        let tid2 = target(&doc2);
        let mut r2 = WgpuRasterizer::new_native_headless(color).unwrap();
        let mut style2 = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style2.diameter = 512.0;
        let dabs2 = [
            make_dab([180.0, 200.0], 120.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
            make_dab([480.0, 200.0], 120.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0),
            make_dab([800.0, 200.0], 120.0, [0.1, 0.2, 0.95, 1.0], 1.0, 1.0),
        ];
        submit_ready(
            &mut r2,
            FramePacket {
                view: fit_view,
                dabs: &dabs2,
                dab_batches: &[
                    make_batch(tid2, 2, DabBatchKind::Persistent, true, false, 0, 1, style2.clone(), extent),
                    make_batch(tid2, 2, DabBatchKind::Preview, false, false, 1, 1, style2.clone(), extent),
                    make_batch(tid2, 2, DabBatchKind::Preview, false, false, 2, 1, style2.clone(), extent),
                ],
                ..packet(doc2.scene(), extent)
            },
        )
        .unwrap();
        complete(&r2);
        assert_eq!(r2.stamp.active.as_ref().unwrap().storage, StorageMode::Scalar);
        assert!(r2.stamp.pools[StorageMode::ColorSdr.index()].is_none());
        let live2 = r2.readback_srgb_rgba8().unwrap();
        let first_prev = rgba8_at(&live2, extent[0], 480, 200);
        let second_prev = rgba8_at(&live2, extent[0], 800, 200);
        assert!(first_prev[0] > 180 && first_prev[3] > 200);
        assert_eq!(second_prev[3], 0);
    }

    #[test]
    fn serialized_early_undo_redo_grain_backing_failure_and_discarded_submission() {
        use layer_engine::{PenEvent, PenPhase, SampleFlags, ToolKind};
        use layer_ui::{CommandId, Platform, PreferenceAction, PreferenceId, PreferenceValue, UiAction, UiSession};

        let extent = [2048u32, 2048];
        let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };

        let make_session = || {
            let mut doc = doc_with_color(extent, color);
            let owner = doc.scene().order()[0];
            let tid = target(&doc);
            doc.working.occurrence = Some(owner);
            doc.working.target = Some(tid);
            let r = WgpuRasterizer::new_native_headless(color).unwrap();
            let mut s = UiSession::new(r, doc, extent, Platform::Gtk).unwrap();
            s.dispatch(UiAction::Preferences {
                action: PreferenceAction::Edit {
                    id: PreferenceId::Feedback,
                    value: PreferenceValue::Bool(false),
                },
            })
            .unwrap();
            s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::DualTexture as u32 })
                .unwrap();
            s.dispatch(UiAction::SetBrushSize { value: 420.0 }).unwrap();
            s.dispatch(UiAction::SetBrushOpacity { value: 1.0 }).unwrap();
            s.dispatch(UiAction::SetColor { rgba: [0.85, 0.15, 0.15, 1.0] })
                .unwrap();
            s
        };
        let settle_session = |s: &mut UiSession<WgpuRasterizer>, clock: &mut u64| {
            let deadline = Instant::now() + Duration::from_secs(20);
            loop {
                *clock += 16_000_000;
                s.frame(*clock, *clock).unwrap();
                s.renderer_mut().wait_idle().unwrap();
                let eng = s.engine();
                if eng.backend().artwork_frame.is_some()
                    && !s.holding_input()
                    && !eng.has_pending_input()
                    && !eng.has_pending_document_edits()
                    && !eng.raster_backing_pending()
                    && !eng.backend().has_pending_submission()
                    && !eng.backend().stamp.merge_pending()
                    && !s.defers(&UiAction::Invoke { command: CommandId::Undo })
                {
                    break;
                }
                assert!(Instant::now() < deadline);
            }
        };
        let send_events = |s: &mut UiSession<WgpuRasterizer>, events: &[PenEvent]| {
            for &ev in events {
                s.pen(ev);
                while s.engine().has_pending_input() {
                    s.frame(ev.timestamp_ns, ev.timestamp_ns).unwrap();
                    s.renderer_mut().wait_idle().unwrap();
                }
            }
        };
        let build_events = |s: &UiSession<WgpuRasterizer>| -> Vec<PenEvent> {
            let [a, b, c, d, x0, y0] = s.camera().document_to_surface();
            let rev = s.camera().revision;
            (0..=14usize)
                .map(|i| {
                    let t = i as f32 / 14.0;
                    let phase = if i == 0 {
                        PenPhase::Down
                    } else if i == 14 {
                        PenPhase::Up
                    } else {
                        PenPhase::Move
                    };
                    let px = 180.0 + 1680.0 * t;
                    let py = 180.0 + 1680.0 * t;
                    PenEvent {
                        device_id: 1,
                        sequence: i as u64 + 1,
                        timestamp_ns: (i as u64 + 1) * 8_000_000,
                        view_revision: rev,
                        phase,
                        tool: ToolKind::Pen,
                        surface_position: Point { x: a * px + c * py + x0, y: b * px + d * py + y0 },
                        pressure: if phase == PenPhase::Up { 0.0 } else { 0.9 },
                        tilt_radians: [0.0; 2],
                        twist_radians: 0.0,
                        distance: 0.0,
                        flags: SampleFlags::PRIMARY,
                    }
                })
                .collect()
        };

        let mut r_clock = 200_000_000u64;
        let mut ref_s = make_session();
        settle_session(&mut ref_s, &mut r_clock);
        let ref_events = build_events(&ref_s);
        send_events(&mut ref_s, &ref_events);
        settle_session(&mut ref_s, &mut r_clock);
        let expected = canonical_pixels(ref_s.renderer_mut());

        let mut t_clock = 200_000_000u64;
        let mut test_s = make_session();
        settle_session(&mut test_s, &mut t_clock);
        let test_events = build_events(&test_s);
        send_events(&mut test_s, &test_events);
        assert!(test_s.renderer_mut().stamp.merge_pending());
        test_s
            .dispatch(UiAction::SetToolSetting { id: "grain_depth".into(), value: 0.0 })
            .unwrap();
        test_s
            .dispatch(UiAction::SetToolSetting { id: "grain_invert".into(), value: 1.0 })
            .unwrap();
        test_s.dispatch(UiAction::Invoke { command: CommandId::Undo }).unwrap();
        test_s.dispatch(UiAction::Invoke { command: CommandId::Redo }).unwrap();
        settle_session(&mut test_s, &mut t_clock);
        let actual = canonical_pixels(test_s.renderer_mut());
        assert_eq!(crate::test_support::max_error(&actual, &expected), 0.0);
        assert_eq!(test_s.engine().undo_len(), 1);
        assert_eq!(test_s.engine().redo_len(), 0);

        let cp_before = test_s.engine().checkpoint();
        test_s.dispatch(UiAction::SelectBrush { id: DefaultBrushPreset::Paintbrush as u32 }).unwrap();
        test_s.dispatch(UiAction::SetBrushSize { value: 96.0 }).unwrap();
        test_s.dispatch(UiAction::SetColor { rgba: [0.1, 0.9, 0.2, 1.0] }).unwrap();
        let [a, b, c, d, x0, y0] = test_s.camera().document_to_surface();
        let rev = test_s.camera().revision;
        test_s.pen(PenEvent {
            device_id: 1,
            sequence: 50,
            timestamp_ns: t_clock + 10_000_000,
            view_revision: rev,
            phase: PenPhase::Down,
            tool: ToolKind::Pen,
            surface_position: Point { x: a * 300.0 + c * 300.0 + x0, y: b * 300.0 + d * 300.0 + y0 },
            pressure: 0.9,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            flags: SampleFlags::PRIMARY,
        });
        test_s.pen(PenEvent {
            device_id: 1,
            sequence: 51,
            timestamp_ns: t_clock + 20_000_000,
            view_revision: rev,
            phase: PenPhase::Up,
            tool: ToolKind::Pen,
            surface_position: Point { x: a * 340.0 + c * 300.0 + x0, y: b * 340.0 + d * 300.0 + y0 },
            pressure: 0.0,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            flags: SampleFlags::PRIMARY,
        });
        test_s
            .renderer_mut()
            .raster
            .as_ref()
            .unwrap()
            .set_backing_error(Some("forced backing failure".into()));
        t_clock += 30_000_000;
        let _ = test_s.frame(t_clock, t_clock);
        test_s.renderer_mut().raster.as_ref().unwrap().set_backing_error(None);
        assert_eq!(test_s.engine().checkpoint(), cp_before);
        assert_eq!(test_s.engine().undo_len(), 1);
        assert_eq!(test_s.engine().redo_len(), 0);
        assert!(test_s.capture_session().is_ok());

        let discard_doc = doc_with_color([256, 256], color);
        let discard_tid = target(&discard_doc);
        let mut r_discard = WgpuRasterizer::new_native_headless(color).unwrap();
        submit_settled(&mut r_discard, packet(discard_doc.scene(), [256, 256]));
        let pub_discard = layer_core::raster::RasterRevision::pending();
        let d_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        let d_dab = [make_dab([128.0, 128.0], 24.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
        r_discard.test.discard_frame = true;
        submit_ready(
            &mut r_discard,
            FramePacket {
                dabs: &d_dab,
                dab_batches: &[make_batch(discard_tid, 1, DabBatchKind::Persistent, true, true, 0, 1, d_style, [256, 256])],
                stamp_publication: Some((discard_tid, &pub_discard)),
                ..packet(discard_doc.scene(), [256, 256])
            },
        )
        .unwrap();
        assert!(pub_discard.failed());
        r_discard.reconcile_stamp_frame();
        assert!(r_discard.stamp.predecessor.is_none());
        submit_settled(&mut r_discard, packet(discard_doc.scene(), [256, 256]));
        assert_eq!(pixel_at(&canonical_pixels(&mut r_discard), 256, 128, 128)[3], 0.0);
    }

#[test]
fn prediction_scratch_charges_renderer_budget_and_drops_under_tight_headroom() {
    let extent = [256u32, 256];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(&mut r, packet(doc.scene(), extent));

    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let real_dab = [make_dab([64.0, 64.0], 24.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
    let preview_dab = [make_dab([180.0, 180.0], 24.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &real_dab,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let display_used_before = r.scene_tiers.display.used();
    r.stamp.preview_tier.set_limit(1024, 0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &preview_dab,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(r.stamp.preview_tier.used(), 0);
    assert_eq!(r.scene_tiers.display.used(), display_used_before);
    assert!(r.stamp.preview_pools[StorageMode::Scalar.index()].is_none());

    r.stamp.preview_tier.set_limit(u64::MAX, 0);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &preview_dab,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    let charged = r.stamp.preview_tier.used();
    assert!(charged > 0);
    assert_eq!(r.scene_tiers.display.used() - display_used_before, charged);

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64)[3] > 0.9);
    assert_eq!(pixel_at(&canonical_pixels(&mut r), extent[0], 180, 180)[3], 0.0);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.preview_tier.used(), 0);
    assert!(r.stamp.preview_pools[StorageMode::Scalar.index()].is_none());
}

#[test]
fn prediction_scratch_keeps_retired_growth_charge_until_gpu_completion_and_yields_when_idle() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let slot_bytes = StorageMode::Scalar.slot_bytes();
    r.stamp.preview_tier.set_limit(384 * slot_bytes, 0);

    let mut enc1 = submission::CommandEncoder::new(&r.device, &Default::default());
    let first = r
        .stamp
        .try_alloc_preview_slots(&r.device, &mut enc1, StorageMode::Scalar, 64)
        .expect("initial 64 slots fit");
    assert_eq!(r.stamp.preview_tier.used(), 64 * slot_bytes);
    enc1.submit(&r.queue);
    r.device.wait_queue().unwrap();
    r.device.retirement_handle().flush().unwrap();
    r.stamp.reconcile_pools();

    let mut discarded = submission::CommandEncoder::new(&r.device, &Default::default());
    let rolled = r
        .stamp
        .try_alloc_preview_slots(&r.device, &mut discarded, StorageMode::Scalar, 64)
        .expect("64 -> 128 fits in 384 slots");
    assert_eq!(rolled.len(), 64);
    assert_eq!(r.stamp.preview_tier.used(), 192 * slot_bytes);
    drop(discarded);
    r.stamp.reconcile_pools();
    assert_eq!(r.stamp.preview_tier.used(), 64 * slot_bytes);
    assert_eq!(
        r.stamp.preview_pools[StorageMode::Scalar.index()]
            .as_ref()
            .unwrap()
            .capacity,
        64
    );

    let mut grow_to_128 = submission::CommandEncoder::new(&r.device, &Default::default());
    let second = r
        .stamp
        .try_alloc_preview_slots(&r.device, &mut grow_to_128, StorageMode::Scalar, 64)
        .expect("64 -> 128 growth fits");
    assert_eq!(r.stamp.preview_tier.used(), 192 * slot_bytes);

    let mut blocked_256 = submission::CommandEncoder::new(&r.device, &Default::default());
    assert!(
        r.stamp
            .try_alloc_preview_slots(&r.device, &mut blocked_256, StorageMode::Scalar, 64)
            .is_none(),
        "128 -> 256 must be refused while 64 + 128 are both still live"
    );
    drop(blocked_256);

    let grow_sub = grow_to_128.submission();
    grow_to_128.submit(&r.queue);
    r.device.wait_queue().unwrap();
    r.device.retirement_handle().flush().unwrap();
    r.stamp.reconcile_pools();
    assert_eq!(r.stamp.preview_tier.used(), 128 * slot_bytes);

    let mut grow_to_256 = submission::CommandEncoder::new(&r.device, &Default::default());
    let third = r
        .stamp
        .try_alloc_preview_slots(&r.device, &mut grow_to_256, StorageMode::Scalar, 64)
        .expect("128 -> 256 fits after 64-slot buffer completes");
    assert_eq!(r.stamp.preview_tier.used(), 384 * slot_bytes);
    let sub_256 = grow_to_256.submission();
    grow_to_256.submit(&r.queue);
    r.device.wait_queue().unwrap();
    r.device.retirement_handle().flush().unwrap();
    r.stamp.reconcile_pools();
    assert_eq!(r.stamp.preview_tier.used(), 256 * slot_bytes);

    let pool = r.stamp.preview_pools[StorageMode::Scalar.index()].as_mut().unwrap();
    pool.retire(None, first);
    pool.retire(Some(grow_sub), second);
    pool.retire(Some(sub_256), third);
    r.stamp.reconcile_pools();
    assert_eq!(r.stamp.preview_tier.used(), 0);
    assert!(r.stamp.preview_pools[StorageMode::Scalar.index()].is_none());
}

#[test]
fn real_pool_growth_releases_idle_prediction_scratch_within_budget() {
    let extent = [640u32, 512];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    submit_settled(&mut r, packet(doc.scene(), extent));

    let slot_bytes = StorageMode::Scalar.slot_bytes();
    let paint_base = r.raster_tiers.paint.used();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let mut real_64 = Vec::with_capacity(64);
    for ty in 0..8u32 {
        for tx in 0..8u32 {
            real_64.push(make_dab(
                [(tx * 64 + 32) as f32, (ty * 64 + 32) as f32],
                8.0,
                [0.9, 0.1, 0.1, 1.0],
                1.0,
                1.0,
            ));
        }
    }
    let preview_dab = [make_dab([544.0, 96.0], 8.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &real_64,
            dab_batches: &[make_batch(
                tid,
                1,
                DabBatchKind::Persistent,
                true,
                false,
                0,
                real_64.len() as u32,
                style.clone(),
                extent,
            )],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &preview_dab,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    r.device.wait_queue().unwrap();
    r.device.retirement_handle().flush().unwrap();
    r.stamp.clear_preview();
    r.stamp.reconcile_pools();

    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().active_slots(), 64);
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().first_capacity(), 64);
    assert_eq!(r.stamp.preview_tier.used(), 64 * slot_bytes);
    assert!(r.stamp.preview_pools[StorageMode::Scalar.index()].is_some());

    let headroom = 96 * slot_bytes;
    let combined_budget = (64 + 64) * slot_bytes + headroom;
    r.stamp.preview_tier.set_limit(64 * slot_bytes + headroom, 0);
    assert_eq!(r.stamp.preview_tier.headroom(residency::Class::Refinement), headroom);
    assert_eq!(
        (r.raster_tiers.paint.used() - paint_base) + r.stamp.preview_tier.used(),
        128 * slot_bytes
    );

    let extra_real = [make_dab([544.0, 32.0], 8.0, [0.9, 0.1, 0.1, 1.0], 1.0, 1.0)];
    let grow_batch = make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent);
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    r.encode_stamp_batch(
        &mut enc,
        &grow_batch,
        &extra_real,
        false,
        crate::test_support::view(extent),
        false,
    )
    .unwrap();
    assert_eq!(r.stamp.preview_tier.used(), 0);
    assert!(r.stamp.preview_pools[StorageMode::Scalar.index()].is_none());
    let peak_combined = (r.raster_tiers.paint.used() - paint_base) + r.stamp.preview_tier.used();
    assert_eq!(peak_combined, 192 * slot_bytes);
    assert!(peak_combined <= combined_budget);
    enc.submit(&r.queue);
    r.device.wait_queue().unwrap();
    r.device.retirement_handle().flush().unwrap();
    r.stamp.reconcile_pools();
    assert_eq!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().unwrap().first_capacity(), 128);
    assert_eq!(r.raster_tiers.paint.used() - paint_base, 128 * slot_bytes);

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    assert!(pixel_at(&canonical_pixels(&mut r), extent[0], 544, 32)[3] > 0.9);
}

#[test]
fn prediction_scratch_allocates_under_display_floor_when_visible_headroom_suffices() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let slot_bytes = StorageMode::Scalar.slot_bytes();
    let needed = 64 * slot_bytes;
    let display_used = r.scene_tiers.display.used();
    r.scene_tiers.display.set_limit(display_used + 2 * needed, display_used + 2 * needed);
    assert_eq!(r.stamp.preview_tier.headroom(residency::Class::Refinement), 0);
    assert!(r.stamp.preview_tier.headroom(residency::Class::Visible) >= needed);
    let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
    let slots = r
        .stamp
        .try_alloc_preview_slots(&r.device, &mut enc, StorageMode::Scalar, 1)
        .expect("live prediction scratch uses visible headroom when display floor zeroes refinement headroom");
    assert_eq!(slots.len(), 1);
    assert_eq!(r.stamp.preview_tier.used(), needed);
}

#[test]
fn pack2x16float_matches_core_f16_subnormal_rounding() {
    let subnormal_mid = 2.0_f32.powi(-25) * 1.5;
    let subnormal_half = 2.0_f32.powi(-25);
    let packed = binning::pack2x16float(subnormal_mid, subnormal_half);
    assert_eq!(packed & 0xffff, u32::from(layer_core::color::f16::from_f32(subnormal_mid).to_bits()));
    assert_eq!(packed >> 16, u32::from(layer_core::color::f16::from_f32(subnormal_half).to_bits()));
    assert_eq!(packed & 0xffff, 1);
    assert_eq!(packed >> 16, 0);
}

#[test]
fn live_stamp_stroke_is_visible_on_tiled_canvas_at_native_zoom() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [4248u32, 2832];
    let viewport = [1972u32, 1314];
    let tx = (viewport[0] as f32 - extent[0] as f32) * 0.5;
    let ty = (viewport[1] as f32 - extent[1] as f32) * 0.5;
    let view = layer_render::ViewState {
        width_px: viewport[0],
        height_px: viewport[1],
        document_to_surface: [1.0, 0.0, 0.0, 1.0, tx, ty],
    };
    let inv = ViewTransform {
        revision: 0,
        surface_to_document: [1.0, 0.0, 0.0, 1.0, -tx, -ty],
    };
    let mut doc = paint_document(extent, "Paint");
    let working = doc.scene().order()[0];
    doc.working.occurrence = Some(working);
    doc.working.target = doc.scene().source_target(working);
    let (mut input, consumer) = input_queue(64);
    let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: true,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 48.0;
    brush.color_rgba_linear = [0.95, 0.05, 0.05, 1.0];
    engine.set_brush(brush).unwrap();

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || !engine.backend().display_published()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };
    settle(&mut engine);

    let cx = viewport[0] as f32 * 0.5;
    let cy = viewport[1] as f32 * 0.5;
    let mut seq = 1u64;
    let mut ts = 10_000_000u64;
    for step in 0..12 {
        let phase = if step == 0 { PenPhase::Down } else { PenPhase::Move };
        let dx = -120.0 + step as f32 * 24.0;
        input
            .push(PenEvent {
                device_id: 1,
                sequence: seq,
                timestamp_ns: ts,
                view_revision: 0,
                surface_position: Point { x: cx + dx, y: cy },
                pressure: 1.0,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        seq += 1;
        ts += 5_000_000;
        while engine.has_pending_input() {
            engine.render_frame_at(ts).unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    }
    let live_deadline = Instant::now() + Duration::from_secs(2);
    while engine.backend().stamp.active.is_none()
        || engine.backend().has_pending_submission()
    {
        assert!(
            Instant::now() < live_deadline,
            "timed out waiting for live stamp: active={} pending_sub={} next={:?} dabs={} has_active={} pending_edits={}",
            engine.backend().stamp.active.is_some(),
            engine.backend().has_pending_submission(),
            engine.backend().next_frame(),
            engine.backend().metrics.dabs,
            engine.has_active_stroke(),
            engine.has_pending_document_edits(),
        );
        ts += 5_000_000;
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    assert!(engine.has_active_stroke());
    assert!(engine.backend().stamp.active.is_some());
    let plan = engine.backend().scale_display.as_ref().unwrap().plan;
    assert_eq!(plan.level, 0);
    let sample = |pixels: &[[f32; 4]], plan: crate::display_mips::Plan, x: u32, y: u32| -> [f32; 4] {
        let sx = (x - plan.bounds.min_x()) >> plan.level;
        let sy = (y - plan.bounds.min_y()) >> plan.level;
        pixels[(sy * plan.size[0] + sx) as usize]
    };
    let live_display = crate::scene::scale::tests::display_pixels(engine.backend());
    let doc_cx = (cx - tx) as u32;
    let doc_cy = (cy - ty) as u32;
    let live_px = sample(&live_display, plan, doc_cx, doc_cy);
    assert!(
        live_px[3] > 0.8 && live_px[0] > 0.7 && live_px[1] < 0.2 && live_px[2] < 0.2,
        "live stamp ink at 100% zoom on tiled canvas must be visible before pen-up, got {live_px:?}"
    );

    input
        .push(PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: ts,
            view_revision: 0,
            surface_position: Point { x: cx + 144.0, y: cy },
            pressure: 0.0,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase: PenPhase::Up,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        })
        .unwrap();
    ts += 5_000_000;
    while engine.has_pending_input() {
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    settle(&mut engine);
    let settled_display = crate::scene::scale::tests::display_pixels(engine.backend());
    let settled_px = sample(&settled_display, plan, doc_cx, doc_cy);
    for ch in 0..4 {
        assert!(
            (live_px[ch] - settled_px[ch]).abs() < 0.05,
            "live vs settled mismatch at channel {ch}: live={live_px:?} settled={settled_px:?}"
        );
    }
}

#[test]
fn pen_down_drains_pending_stamp_merge_and_idle_uses_larger_chunks() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [3584u32, 2304];
    let make_engine = || {
        let mut doc = paint_document(extent, "Paint");
        let working = doc.scene().order()[0];
        doc.working.occurrence = Some(working);
        doc.working.target = doc.scene().source_target(working);
        let (input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let zoom = 0.4f32;
        let mut view = crate::test_support::view([
            (extent[0] as f32 * zoom).round() as u32,
            (extent[1] as f32 * zoom).round() as u32,
        ]);
        view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
        let inv = ViewTransform {
            revision: 0,
            surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0],
        };
        let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                ..Default::default()
            })
            .unwrap();
        (input, engine, zoom)
    };
    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || !engine.backend().display_published()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 320.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.color_rgba_linear = [0.75, 0.12, 0.08, 1.0];

    let mut brush2 = brush.clone();
    brush2.diameter = 64.0;
    brush2.color_rgba_linear = [0.08, 0.22, 0.85, 1.0];

    let pen = |seq: u64, ts: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: 0,
        phase,
        tool: ToolKind::Pen,
        surface_position: Point { x, y },
        pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: SampleFlags::PRIMARY,
    };

    let (mut idle_in, mut idle_engine, zoom) = make_engine();
    let stroke1: Vec<PenEvent> = {
        let mut pts = Vec::new();
        for row in 0..4usize {
            let y = (256.0 + row as f32 * 560.0) * zoom;
            let xs: [f32; 4] = if row % 2 == 0 {
                [220.0, 1200.0, 2300.0, 3320.0]
            } else {
                [3320.0, 2300.0, 1200.0, 220.0]
            };
            for x in xs {
                pts.push((x * zoom, y));
            }
        }
        let n = pts.len();
        pts.into_iter()
            .enumerate()
            .map(|(i, (x, y))| {
                let phase = if i == 0 {
                    PenPhase::Down
                } else if i + 1 == n {
                    PenPhase::Up
                } else {
                    PenPhase::Move
                };
                pen((i + 1) as u64, (i as u64 + 1) * 10_000_000, phase, x, y)
            })
            .collect()
    };
    let stroke2 = vec![
        pen(40, 300_000_000, PenPhase::Down, 600.0 * zoom, 1000.0 * zoom),
        pen(41, 310_000_000, PenPhase::Move, 1400.0 * zoom, 1000.0 * zoom),
        pen(42, 320_000_000, PenPhase::Up, 1400.0 * zoom, 1000.0 * zoom),
    ];

    idle_engine.set_brush(brush.clone()).unwrap();
    settle(&mut idle_engine);
    for &ev in &stroke1 {
        idle_in.push(ev).unwrap();
        while idle_engine.has_pending_input() {
            idle_engine.render_frame_at(ev.timestamp_ns).unwrap();
            idle_engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(idle_engine.backend().stamp.merge_pending());
    let total_pages = idle_engine.backend().stamp.merging.as_ref().unwrap().pages.len();
    assert!(
        total_pages > MERGE_CHUNK_PAGES + IDLE_MERGE_CHUNK_PAGES,
        "expected > {} pages to verify idle chunking, got {total_pages}",
        MERGE_CHUNK_PAGES + IDLE_MERGE_CHUNK_PAGES
    );
    let after_pen_up = idle_engine.backend().stamp.merging.as_ref().unwrap().next_page;
    assert_eq!(after_pen_up, MERGE_CHUNK_PAGES);
    idle_engine.render_frame_at(250_000_000).unwrap();
    idle_engine.backend_mut().wait_idle().unwrap();
    let after_idle_tick = idle_engine.backend().stamp.merging.as_ref().unwrap().next_page;
    assert_eq!(
        after_idle_tick - after_pen_up,
        IDLE_MERGE_CHUNK_PAGES,
        "idle settle should merge IDLE_MERGE_CHUNK_PAGES per tick"
    );
    settle(&mut idle_engine);
    idle_engine.set_brush(brush2.clone()).unwrap();
    for &ev in &stroke2 {
        idle_in.push(ev).unwrap();
        while idle_engine.has_pending_input() {
            idle_engine.render_frame_at(ev.timestamp_ns).unwrap();
            idle_engine.backend_mut().wait_idle().unwrap();
        }
    }
    settle(&mut idle_engine);
    let expected = canonical_pixels(idle_engine.backend_mut());

    let (mut urgent_in, mut urgent_engine, _) = make_engine();
    urgent_engine.set_brush(brush).unwrap();
    settle(&mut urgent_engine);
    for &ev in &stroke1 {
        urgent_in.push(ev).unwrap();
        while urgent_engine.has_pending_input() {
            urgent_engine.render_frame_at(ev.timestamp_ns).unwrap();
            urgent_engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(urgent_engine.backend().stamp.merge_pending());
    assert_eq!(
        urgent_engine.backend().stamp.merging.as_ref().unwrap().next_page,
        MERGE_CHUNK_PAGES
    );

    urgent_engine.set_brush(brush2).unwrap();
    for &ev in &stroke2 {
        urgent_in.push(ev).unwrap();
    }
    urgent_engine.render_frame_at(320_000_000).unwrap();
    urgent_engine.backend_mut().wait_idle().unwrap();
    assert!(
        !urgent_engine.backend().stamp.merge_pending(),
        "new pen-down must drain pending stamp merge on the next tick"
    );
    while urgent_engine.has_pending_input() {
        urgent_engine.render_frame_at(330_000_000).unwrap();
        urgent_engine.backend_mut().wait_idle().unwrap();
    }
    settle(&mut urgent_engine);
    let actual = canonical_pixels(urgent_engine.backend_mut());
    let diff = crate::test_support::max_error(&actual, &expected);
    assert!(diff < 1e-4, "expedited merge differed from settled reference by {diff}");
}

#[test]
fn urgent_stamp_handoff_starts_next_stroke_on_first_move_frame() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [3584u32, 2304];
    let make_engine = || {
        let mut doc = paint_document(extent, "Paint");
        let working = doc.scene().order()[0];
        doc.working.occurrence = Some(working);
        doc.working.target = doc.scene().source_target(working);
        let (input, consumer) = input_queue(256);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let zoom = 0.4f32;
        let mut view = crate::test_support::view([
            (extent[0] as f32 * zoom).round() as u32,
            (extent[1] as f32 * zoom).round() as u32,
        ]);
        view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
        let inv = ViewTransform {
            revision: 0,
            surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0],
        };
        let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                ..Default::default()
            })
            .unwrap();
        (input, engine, zoom)
    };
    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || !engine.backend().display_published()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 320.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.color_rgba_linear = [0.75, 0.12, 0.08, 1.0];

    let mut brush2 = brush.clone();
    brush2.diameter = 64.0;
    brush2.color_rgba_linear = [0.08, 0.22, 0.85, 1.0];

    let pen = |seq: u64, ts: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: 0,
        phase,
        tool: ToolKind::Pen,
        surface_position: Point { x, y },
        pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: SampleFlags::PRIMARY,
    };

    let (mut idle_in, mut idle_engine, zoom) = make_engine();
    let stroke1: Vec<PenEvent> = {
        let mut pts = Vec::new();
        for row in 0..4usize {
            let y = (256.0 + row as f32 * 560.0) * zoom;
            let xs: [f32; 4] = if row % 2 == 0 {
                [220.0, 1200.0, 2300.0, 3320.0]
            } else {
                [3320.0, 2300.0, 1200.0, 220.0]
            };
            for x in xs {
                pts.push((x * zoom, y));
            }
        }
        let n = pts.len();
        pts.into_iter()
            .enumerate()
            .map(|(i, (x, y))| {
                let phase = if i == 0 {
                    PenPhase::Down
                } else if i + 1 == n {
                    PenPhase::Up
                } else {
                    PenPhase::Move
                };
                pen((i + 1) as u64, (i as u64 + 1) * 10_000_000, phase, x, y)
            })
            .collect()
    };
    let s2_down = pen(40, 300_000_000, PenPhase::Down, 600.0 * zoom, 1000.0 * zoom);
    let s2_move = pen(41, 310_000_000, PenPhase::Move, 1400.0 * zoom, 1000.0 * zoom);
    let s2_up = pen(42, 320_000_000, PenPhase::Up, 1400.0 * zoom, 1000.0 * zoom);

    idle_engine.set_brush(brush.clone()).unwrap();
    settle(&mut idle_engine);
    for &ev in &stroke1 {
        idle_in.push(ev).unwrap();
        while idle_engine.has_pending_input() {
            idle_engine.render_frame_at(ev.timestamp_ns).unwrap();
            idle_engine.backend_mut().wait_idle().unwrap();
        }
    }
    settle(&mut idle_engine);
    idle_engine.set_brush(brush2.clone()).unwrap();
    for ev in [s2_down, s2_move, s2_up] {
        idle_in.push(ev).unwrap();
        while idle_engine.has_pending_input() {
            idle_engine.render_frame_at(ev.timestamp_ns).unwrap();
            idle_engine.backend_mut().wait_idle().unwrap();
        }
    }
    settle(&mut idle_engine);
    let expected = canonical_pixels(idle_engine.backend_mut());

    let (mut urgent_in, mut urgent_engine, _) = make_engine();
    urgent_engine.set_brush(brush).unwrap();
    settle(&mut urgent_engine);
    for &ev in &stroke1 {
        urgent_in.push(ev).unwrap();
        while urgent_engine.has_pending_input() {
            urgent_engine.render_frame_at(ev.timestamp_ns).unwrap();
            urgent_engine.backend_mut().wait_idle().unwrap();
        }
    }
    assert!(urgent_engine.backend().stamp.merge_pending());
    assert!(urgent_engine.backend().stamp.merging.as_ref().unwrap().pages.len() > 64);

    urgent_engine.set_brush(brush2).unwrap();
    let submissions_before = urgent_engine.backend().metrics().submissions;
    urgent_in.push(s2_down).unwrap();
    urgent_in.push(s2_move).unwrap();
    urgent_engine.render_frame_at(310_000_000).unwrap();

    assert!(!urgent_engine.backend().stamp.merge_pending());
    assert!(!urgent_engine.backend().has_pending_submission());
    assert!(urgent_engine.has_active_stroke());
    assert!(!urgent_engine.has_pending_input());
    assert_eq!(urgent_engine.backend().metrics().submissions - submissions_before, 1);

    urgent_in.push(s2_up).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while urgent_engine.has_pending_input() {
        assert!(Instant::now() < deadline);
        urgent_engine.render_frame_at(320_000_000).unwrap();
        urgent_engine.backend_mut().wait_idle().unwrap();
    }
    settle(&mut urgent_engine);
    assert_eq!(urgent_engine.undo_len(), 2);
    let actual = canonical_pixels(urgent_engine.backend_mut());
    let diff = crate::test_support::max_error(&actual, &expected);
    assert!(diff < 1e-4, "urgent handoff differed from settled reference by {diff}");
}

#[test]
fn cancelling_active_stamp_stroke_while_previous_compresses_preserves_previous_pixels_and_undo() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [512u32, 512];
    let make_engine = || {
        let mut doc = paint_document(extent, "Paint");
        let working = doc.scene().order()[0];
        doc.working.occurrence = Some(working);
        doc.working.target = doc.scene().source_target(working);
        let (input, consumer) = input_queue(64);
        let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let view = crate::test_support::view(extent);
        let mut engine = CanvasEngine::new(r, doc, consumer, view, ViewTransform::IDENTITY).unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                ..Default::default()
            })
            .unwrap();
        (input, engine)
    };
    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.backend().artwork_frame.is_none()
            || engine.has_pending_document_edits()
            || engine.backend().has_pending_submission()
            || engine.backend().stamp.merge_pending()
            || !engine.backend().display_published()
            || engine.backend().next_frame() != layer_render::FrameDemand::Wait
        {
            assert!(Instant::now() < deadline);
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
    };
    let pen = |seq: u64, ts: u64, phase: PenPhase, x: f32, y: f32| PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: 0,
        phase,
        tool: ToolKind::Pen,
        surface_position: Point { x, y },
        pressure: if matches!(phase, PenPhase::Up | PenPhase::Cancel) { 0.0 } else { 1.0 },
        tilt_radians: [0.0; 2],
        twist_radians: 0.0,
        distance: 0.0,
        flags: SampleFlags::PRIMARY,
    };

    let mut brush1 = default_brush(DefaultBrushPreset::Paintbrush);
    brush1.diameter = 48.0;
    brush1.stabilization.strength = 0.0;
    brush1.taper.mode = layer_core::TaperMode::Off;
    brush1.color_rgba_linear = [0.85, 0.12, 0.10, 1.0];

    let mut brush2 = brush1.clone();
    brush2.diameter = 64.0;
    brush2.color_rgba_linear = [0.10, 0.20, 0.90, 1.0];

    let s1 = [
        pen(1, 10_000_000, PenPhase::Down, 80.0, 220.0),
        pen(2, 20_000_000, PenPhase::Move, 260.0, 220.0),
        pen(3, 30_000_000, PenPhase::Up, 400.0, 220.0),
    ];

    let (mut ref_in, mut ref_engine) = make_engine();
    ref_engine.set_brush(brush1.clone()).unwrap();
    settle(&mut ref_engine);
    let empty_pixels = canonical_pixels(ref_engine.backend_mut());
    for ev in s1 {
        ref_in.push(ev).unwrap();
    }
    while ref_engine.has_pending_input() {
        ref_engine.render_frame_at(30_000_000).unwrap();
        ref_engine.backend_mut().wait_idle().unwrap();
    }
    settle(&mut ref_engine);
    let expected = canonical_pixels(ref_engine.backend_mut());

    let (mut input, mut engine) = make_engine();
    engine.set_brush(brush1).unwrap();
    settle(&mut engine);

    let hold_backing = engine.backend().prioritize_raster_presentation();
    let subs_before = engine.backend().metrics().submissions;
    input.push(s1[0]).unwrap();
    input.push(s1[1]).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    while engine.has_pending_input() || engine.backend().metrics().submissions == subs_before {
        assert!(Instant::now() < deadline);
        engine.render_frame_at(20_000_000).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    let subs_before_up = engine.backend().metrics().submissions;
    input.push(s1[2]).unwrap();
    while engine.has_pending_input()
        || engine.backend().metrics().submissions == subs_before_up
        || engine.backend().has_pending_submission()
        || engine.backend().stamp.merge_pending()
    {
        assert!(Instant::now() < deadline);
        engine.render_frame_at(30_000_000).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    assert!(engine.has_pending_document_edits());
    assert_eq!(engine.undo_len(), 0);

    engine.set_brush(brush2).unwrap();
    let subs_before_s2 = engine.backend().metrics().submissions;
    input.push(pen(4, 40_000_000, PenPhase::Down, 240.0, 100.0)).unwrap();
    input.push(pen(5, 50_000_000, PenPhase::Move, 240.0, 380.0)).unwrap();
    while engine.has_pending_input() || engine.backend().metrics().submissions == subs_before_s2 {
        assert!(Instant::now() < deadline);
        engine.render_frame_at(50_000_000).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    assert!(engine.has_active_stroke());
    assert_eq!(engine.undo_len(), 0);
    assert!(engine.has_pending_document_edits());
    let with_s2 = canonical_pixels(engine.backend_mut());
    assert!(
        crate::test_support::max_error(&with_s2, &expected) > 0.1,
        "stroke 2 must be visible on display before cancel"
    );

    input.push(pen(6, 60_000_000, PenPhase::Cancel, 240.0, 380.0)).unwrap();
    engine.render_frame_at(60_000_000).unwrap();
    engine.backend_mut().wait_idle().unwrap();
    assert!(!engine.has_active_stroke());
    assert_eq!(engine.undo_len(), 0);
    assert!(engine.has_pending_document_edits());
    let after_cancel_while_compressing = canonical_pixels(engine.backend_mut());
    assert!(
        crate::test_support::max_error(&after_cancel_while_compressing, &expected) < 1e-4,
        "cancelling stroke 2 while stroke 1 compresses must immediately show stroke 1 pixels"
    );

    drop(hold_backing);
    settle(&mut engine);
    assert_eq!(engine.undo_len(), 1);
    let after_settle = canonical_pixels(engine.backend_mut());
    assert!(
        crate::test_support::max_error(&after_settle, &expected) < 1e-4,
        "settled stroke 1 pixels must match after cancelled stroke 2"
    );
    assert!(engine.undo().unwrap());
    settle(&mut engine);
    let after_undo = canonical_pixels(engine.backend_mut());
    assert!(
        crate::test_support::max_error(&after_undo, &empty_pixels) < 1e-4,
        "undo after cancelled stroke 2 must restore empty canvas"
    );
}

#[test]
fn multi_tip_stamp_and_preview_match_and_use_each_tip_image() {
    let extent = [256, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let side = 64u32;
    let tip_a = AssetId::from("test:multi-tip-left");
    let tip_b = AssetId::from("test:multi-tip-right");
    let mut left_bytes = vec![0u8; (side * side) as usize];
    let mut right_bytes = vec![0u8; (side * side) as usize];
    for y in 12..52 {
        for x in 8..28 {
            left_bytes[(y * side + x) as usize] = 255;
        }
        for x in 36..56 {
            right_bytes[(y * side + x) as usize] = 255;
        }
    }
    r.prepare_asset(
        &tip_a,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &left_bytes },
    ).unwrap();
    r.prepare_asset(
        &tip_b,
        HostImage { width: side, height: side, stride: side, format: PixelFormat::R8Unorm, bytes: &right_bytes },
    ).unwrap();

    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.tip = BrushTip::Masks {
        assets: Arc::from([tip_a.clone(), tip_b.clone()]),
        order: layer_core::BrushTipOrder::Repeat,
    };

    let mut d0 = make_dab([64.0, 64.0], 32.0, [0.1, 0.2, 0.8, 1.0], 1.0, 1.0);
    d0.previous[3] = 0.0;
    let mut d1 = make_dab([192.0, 64.0], 32.0, [0.1, 0.2, 0.8, 1.0], 1.0, 1.0);
    d1.previous[3] = 1.0;

    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[d0, d1],
            dab_batches: &[make_batch(tid, 101, DabBatchKind::Persistent, true, true, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);

    assert!(pixel_at(&px, extent[0], 50, 64)[3] > 0.9, "dab 0 samples tip A left half");
    assert!(pixel_at(&px, extent[0], 78, 64)[3] < 0.05, "dab 0 leaves tip A right half clear");
    assert!(pixel_at(&px, extent[0], 178, 64)[3] < 0.05, "dab 1 leaves tip B left half clear");
    assert!(pixel_at(&px, extent[0], 206, 64)[3] > 0.9, "dab 1 samples tip B right half");

    let preview_req = BrushStampRequest {
        style,
        dabs: vec![d0, d1],
        bounds: layer_core::Rect::around([Point { x: 0.0, y: 0.0 }, Point { x: 256.0, y: 128.0 }]),
        shape_strength: None,
        size: extent,
        colored_ground: None,
        pad: false,
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    while !r.request_brush_stamp(4242, &preview_req).unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let prev = loop {
        if let Some(res) = r.take_brush_stamp() {
            break res.unwrap();
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    };
    let mut max_diff = 0.0_f32;
    for y in 0..extent[1] as usize {
        for x in 0..extent[0] as usize {
            let canvas_a = pixel_at(&px, extent[0], x as u32, y as u32)[3];
            let prev_a = f32::from(prev.bytes[y * extent[0] as usize + x]) / 255.0;
            max_diff = max_diff.max((canvas_a - prev_a).abs());
        }
    }
    assert!(max_diff < 0.02, "multi-tip preview must match canvas output, max_diff={max_diff}");

    let builtin_assets: Arc<[AssetId]> = Arc::from([
        AssetId::from(layer_core::ROUGH_BLOB_TIP_ASSET),
        AssetId::from(layer_core::SPLATTER_TIP_ASSET),
        AssetId::from(layer_core::BRISTLE_LINES_TIP_ASSET),
        AssetId::from(layer_core::NARROW_ELLIPSE_TIP_ASSET),
        AssetId::from(layer_core::LEAF_TIP_ASSET),
        AssetId::from(layer_core::SCATTERED_DOTS_TIP_ASSET),
    ]);
    let mut b_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    b_style.tip = BrushTip::Masks {
        assets: builtin_assets,
        order: layer_core::BrushTipOrder::Repeat,
    };
    let mut b_dabs = Vec::new();
    for i in 0..6u32 {
        let mut dab = make_dab([24.0 + i as f32 * 40.0, 64.0], 18.0, [0.2, 0.2, 0.2, 1.0], 1.0, 1.0);
        dab.previous[3] = i as f32;
        b_dabs.push(dab);
    }
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &b_dabs,
            dab_batches: &[make_batch(tid, 102, DabBatchKind::Persistent, true, true, 0, 6, b_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let b_px = canonical_pixels(&mut r);
    for i in 0..6u32 {
        let cx = 24 + i * 40;
        let mut covered = 0u32;
        for y in 46..82 {
            for x in (cx - 18)..(cx + 18) {
                if pixel_at(&b_px, extent[0], x, y)[3] > 0.2 {
                    covered += 1;
                }
            }
        }
        assert!(covered > 50, "built-in tip {i} must paint visible ink, got {covered}");
    }
}

#[test]
fn grain_texture_selection_changes_output_across_every_textured_brush_family() {
    let extent = [256u32, 256];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let custom_id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let custom_asset = AssetId::from(layer_core::paper::paper_asset_id(custom_id).as_str());
    let custom_side = 32u32;
    let mut checker = vec![0u8; (custom_side * custom_side) as usize];
    for y in 0..custom_side {
        for x in 0..custom_side {
            checker[(y * custom_side + x) as usize] = if ((x / 8) + (y / 8)) % 2 == 0 { 250 } else { 15 };
        }
    }
    r.prepare_asset(
        &custom_asset,
        HostImage {
            width: custom_side,
            height: custom_side,
            stride: custom_side,
            format: PixelFormat::R8Unorm,
            bytes: &checker,
        },
    )
    .unwrap();

    let paper_a = AssetId::from(layer_core::paper::paper_asset_id("burlap").as_str());
    let paper_b = AssetId::from(layer_core::paper::paper_asset_id("cracked_earth").as_str());

    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let paper_binding = doc.paper_binding(tid);

    let paint_family = |r: &mut WgpuRasterizer,
                        preset: DefaultBrushPreset,
                        texture: Option<AssetId>,
                        seed_bg: bool|
     -> Vec<[f32; 4]> {
        let mut brush = default_brush(preset);
        brush.diameter = brush.diameter.clamp(28.0, 64.0);
        brush.color_rgba_linear = [0.12, 0.25, 0.72, 1.0];
        if let Some(grain) = &mut brush.grain {
            grain.depth = grain.depth.max(0.85);
            grain.texture = texture;
        }
        let points: Arc<[layer_core::StrokePoint]> = (0..=24u32)
            .map(|i| {
                let t = i as f32 / 24.0;
                layer_core::StrokePoint {
                    position: Point { x: 40.0 + 176.0 * t, y: 128.0 + 18.0 * (t * std::f32::consts::TAU).sin() },
                    pressure: 0.72,
                    tilt: [layer_core::BrushDryMedia::WRITING_TILT_RADIANS, 0.0],
                    twist: 0.0,
                    elapsed_micros: i * 5_000,
                }
            })
            .collect();
        let mut stroke = layer_core::Stroke::new(StrokeId(1), tid, StrokeTool::Brush, brush.clone(), points).unwrap();
        stroke.pen_up = true;
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, color.space, &mut dabs);
        let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.paper = Some(paper_binding.clone());
        let mut all_dabs = Vec::new();
        let mut batches = Vec::new();
        if seed_bg {
            let bg_style = stamp_style(BrushAccumulation::Uniform, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            let bg_dabs: Vec<Dab> = (0..6)
                .map(|i| {
                    let c = if i % 2 == 0 { [0.85, 0.2, 0.1, 1.0] } else { [0.1, 0.75, 0.85, 1.0] };
                    make_dab([48.0 + i as f32 * 32.0, 128.0], 70.0, c, 1.0, 1.0)
                })
                .collect();
            let n = bg_dabs.len() as u32;
            all_dabs.extend(bg_dabs);
            batches.push(make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, n, bg_style, extent));
        }
        let first = all_dabs.len() as u32;
        let count = dabs.len() as u32;
        all_dabs.extend(dabs);
        batches.push(make_batch(tid, 2, DabBatchKind::Persistent, true, true, first, count, style, extent));
        submit_settled(
            r,
            FramePacket {
                reset_layers: true,
                dabs: &all_dabs,
                dab_batches: &batches,
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(r)
    };

    for (preset, seed_bg) in [
        (DefaultBrushPreset::Paintbrush, false),
        (DefaultBrushPreset::DualTexture, false),
        (DefaultBrushPreset::Pencil, false),
        (DefaultBrushPreset::Charcoal, false),
        (DefaultBrushPreset::DryScumble, false),
        (DefaultBrushPreset::TexturedFlat, false),
        (DefaultBrushPreset::OpaqueGouache, false),
        (DefaultBrushPreset::GrainyBlender, true),
        (DefaultBrushPreset::Smudge, true),
    ] {
        let px_a = paint_family(&mut r, preset, Some(paper_a.clone()), seed_bg);
        let px_b = paint_family(&mut r, preset, Some(paper_b.clone()), seed_bg);
        let px_custom = paint_family(&mut r, preset, Some(custom_asset.clone()), seed_bg);
        let diff_ab = crate::test_support::max_error(&px_a, &px_b);
        let diff_ac = crate::test_support::max_error(&px_a, &px_custom);
        assert!(
            diff_ab > 0.02,
            "{preset:?} must change output between built-in paper textures (max diff={diff_ab})"
        );
        assert!(
            diff_ac > 0.02,
            "{preset:?} must change output with imported custom grain texture (max diff={diff_ac})"
        );
    }

    for preset in [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::Pencil] {
        let mut render_pad = |texture: AssetId| -> Vec<u8> {
            let mut brush = default_brush(preset);
            brush.diameter = 40.0;
            if let Some(grain) = &mut brush.grain {
                grain.depth = 0.9;
                grain.texture = Some(texture);
            }
            let points: Arc<[layer_core::StrokePoint]> = (0..=20u32)
                .map(|i| {
                    let t = i as f32 / 20.0;
                    layer_core::StrokePoint {
                        position: Point { x: 24.0 + 144.0 * t, y: 64.0 },
                        pressure: 0.75,
                        tilt: [layer_core::BrushDryMedia::WRITING_TILT_RADIANS, 0.0],
                        twist: 0.0,
                        elapsed_micros: i * 5_000,
                    }
                })
                .collect();
            let mut stroke = layer_core::Stroke::new(StrokeId(1), tid, StrokeTool::Brush, brush.clone(), points).unwrap();
            stroke.pen_up = true;
            let mut dabs = Vec::new();
            layer_engine::DabGenerator::generate(&stroke, color.space, &mut dabs);
            let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
            style.paper = Some(paper_binding.clone());
            let req = BrushStampRequest {
                style,
                dabs,
                bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 192.0, y: 128.0 } },
                shape_strength: None,
                size: [192, 128],
                colored_ground: None,
                pad: false,
            };
            let id = 9001;
            loop {
                if r.request_brush_stamp(id, &req).unwrap() {
                    break;
                }
                r.advance_papers(true, None).unwrap();
            }
            loop {
                if let Some(res) = r.take_brush_stamp() {
                    return res.unwrap().bytes;
                }
                r.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).ok();
            }
        };
        let a = render_pad(paper_a.clone());
        let b = render_pad(paper_b.clone());
        let c = render_pad(custom_asset.clone());
        assert_ne!(a, b, "{preset:?} pad preview must change between built-in paper textures");
        assert_ne!(a, c, "{preset:?} pad preview must change with imported custom grain texture");
    }
}

#[test]
fn paintbrush_preview_strip_matches_downsampled_canvas_stroke() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let pad_w = 536.0_f32;
    let pad_h = 64.0_f32;
    let mut req_id = 70_000u64;

    let interior_metrics = |grid: &[f32], w: usize, h: usize| -> (f32, f32, f32) {
        let inside = |x: usize, y: usize| -> bool {
            if x < 2 || y < 2 || x + 2 >= w || y + 2 >= h {
                return false;
            }
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    if grid[(y as i32 + dy) as usize * w + (x as i32 + dx) as usize] <= 0.60 {
                        return false;
                    }
                }
            }
            true
        };
        let mut sum = 0.0_f64;
        let mut sum2 = 0.0_f64;
        let mut n = 0usize;
        let mut dx_sum = 0.0_f64;
        let mut dx_n = 0usize;
        for y in 2..h.saturating_sub(2) {
            for x in 2..w.saturating_sub(2) {
                if !inside(x, y) {
                    continue;
                }
                let v = grid[y * w + x];
                sum += f64::from(v);
                sum2 += f64::from(v) * f64::from(v);
                n += 1;
                if inside(x + 1, y) {
                    dx_sum += f64::from((v - grid[y * w + x + 1]).abs());
                    dx_n += 1;
                }
            }
        }
        let mean = if n > 0 { sum / n as f64 } else { 0.0 };
        let var = if n > 0 { (sum2 / n as f64 - mean * mean).max(0.0) } else { 0.0 };
        let mean_dx = if dx_n > 0 { dx_sum / dx_n as f64 } else { 0.0 };
        (mean as f32, var.sqrt() as f32, mean_dx as f32)
    };

    let downsample_canvas = |px: &[[f32; 4]], cw: usize, ch: usize, bw: f32, bh: f32, ow: usize, oh: usize| -> Vec<f32> {
        let mut out = vec![0.0_f32; ow * oh];
        for oy in 0..oh {
            let y0 = ((oy as f32) * bh / oh as f32).floor().max(0.0) as usize;
            let y1 = (((oy + 1) as f32) * bh / oh as f32).ceil().min(ch as f32) as usize;
            for ox in 0..ow {
                let x0 = ((ox as f32) * bw / ow as f32).floor().max(0.0) as usize;
                let x1 = (((ox + 1) as f32) * bw / ow as f32).ceil().min(cw as f32) as usize;
                let mut acc = 0.0_f64;
                let mut cnt = 0usize;
                for cy in y0..y1.max(y0 + 1).min(ch) {
                    for cx in x0..x1.max(x0 + 1).min(cw) {
                        acc += f64::from(px[cy * cw + cx][3]);
                        cnt += 1;
                    }
                }
                out[oy * ow + ox] = if cnt > 0 { (acc / cnt as f64) as f32 } else { 0.0 };
            }
        }
        out
    };

    for (label, paper_name, ppi, diameter) in [
        ("cold_press_236ppi_92px", "cold_press", 236.0_f64, 92.0_f32),
        ("cold_press_144ppi_92px", "cold_press", 144.0_f64, 92.0_f32),
        ("drawing_paper_300ppi_92px", "drawing_paper", 300.0_f64, 92.0_f32),
        ("drawing_paper_300ppi_200px", "drawing_paper", 300.0_f64, 200.0_f32),
    ] {
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = diameter;
        let tip_scale = 0.55 * pad_h / diameter;
        let bw = pad_w / tip_scale;
        let bh = pad_h / tip_scale;
        let extent = [bw.ceil() as u32, bh.ceil() as u32];
        let doc = doc_with_color(extent, color);
        let tid = target(&doc);

        let paper_tex = layer_core::paper::built_in_paper(paper_name).unwrap().texture.clone().unwrap();
        let px_per_mm = ppi / 25.4;
        let paper_binding = layer_core::paper::PaperBinding {
            surface: Arc::new(layer_core::paper::PaperSurface {
                texture: paper_tex,
                mapping: layer_core::Affine64([px_per_mm, 0.0, 0.0, px_per_mm, 0.0, 0.0]),
            }),
            target_offset: [0, 0],
        };
        r.prepare_paper_binding(&paper_binding, crate::startup::BRUSH).unwrap();
        while !r.paper_ready(
            &DabStyle { paper: Some(paper_binding.clone()), ..DabStyle::for_brush(&brush, StrokeTool::Brush) },
            crate::startup::BRUSH,
        ).unwrap() {
            r.advance_papers(true, None).unwrap();
        }

        let samples = 120u32;
        let points: Arc<[layer_core::StrokePoint]> = (0..=samples)
            .map(|i| {
                let t = i as f32 / samples as f32;
                let x = bw * (0.08 + 0.84 * t);
                let y = bh * (0.5 + 0.16 * (std::f32::consts::TAU * t).sin());
                let pressure = 0.35 + 0.65 * (std::f32::consts::PI * t).sin().max(0.0).powf(0.7);
                let twist = 0.35 * (std::f32::consts::PI * t).sin().max(0.0);
                layer_core::StrokePoint {
                    position: Point { x, y },
                    pressure,
                    tilt: [layer_core::BrushDryMedia::WRITING_TILT_RADIANS, 0.0],
                    twist,
                    elapsed_micros: i * 5_000,
                }
            })
            .collect();
        let mut stroke = layer_core::Stroke::new(StrokeId(req_id), tid, StrokeTool::Brush, brush.clone(), points).unwrap();
        stroke.pen_up = true;
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, color.space, &mut dabs);
        let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.paper = Some(paper_binding);

        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, req_id, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let canvas_px = canonical_pixels(&mut r);

        for (scale_label, ow, oh) in [("1x", 536u32, 64u32), ("2x", 1024u32, 122u32)] {
            req_id += 1;
            let req = BrushStampRequest {
                style: style.clone(),
                dabs: dabs.clone(),
                bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: bw, y: bh } },
                shape_strength: None,
                size: [ow, oh],
                colored_ground: None,
                pad: false,
            };
            loop {
                if r.request_brush_stamp(req_id, &req).unwrap() {
                    break;
                }
                r.advance_papers(true, None).unwrap();
            }
            let prev = loop {
                if let Some(res) = r.take_brush_stamp() {
                    break res.unwrap();
                }
                r.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).ok();
            };
            let prev_f: Vec<f32> = prev.bytes.iter().map(|&b| f32::from(b) / 255.0).collect();
            let canvas_ds = downsample_canvas(&canvas_px, extent[0] as usize, extent[1] as usize, bw, bh, ow as usize, oh as usize);
            let (cm, cstd, cdx) = interior_metrics(&canvas_ds, ow as usize, oh as usize);
            let (pm, pstd, pdx) = interior_metrics(&prev_f, ow as usize, oh as usize);
            let mut sq = 0.0_f64;
            let mut n = 0usize;
            for (&a, &b) in canvas_ds.iter().zip(&prev_f) {
                if a > 0.35 || b > 0.35 {
                    let d = f64::from(a - b);
                    sq += d * d;
                    n += 1;
                }
            }
            let rms = (sq / n.max(1) as f64).sqrt();
            assert!(
                rms < 0.025 && (cm - pm).abs() < 0.015 && (cstd - pstd).abs() < 0.015,
                "{label} {scale_label}: preview strip drifted from downsampled canvas stroke (canvas=({cm:.4},{cstd:.4},{cdx:.4}) preview=({pm:.4},{pstd:.4},{pdx:.4}) rms={rms:.4})"
            );
        }
    }
}

#[test]
fn wet_stamp_pickup_dilution_blur_and_dry_unchanged() {
    use layer_core::{BrushSnapshot, BrushWetMix, ColorMixSpace, DefaultBrushPreset};
    let extent = [128u32, 64u32];
    let doc = paint_document(extent, "wet-stamp");
    let tid = target(&doc);
    let make_stroke_dabs = |brush: &BrushSnapshot, x0: f32, x1: f32, y: f32, steps: usize, id: u64| {
        let pts: Vec<layer_core::StrokePoint> = (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                layer_core::StrokePoint {
                    position: Point { x: x0 + (x1 - x0) * t, y },
                    pressure: 1.0,
                    tilt: [0.0, 0.0],
                    twist: 0.0,
                    elapsed_micros: i as u32 * 8_000,
                }
            })
            .collect();
        let mut s = layer_core::Stroke::new(StrokeId(id), tid, StrokeTool::Brush, brush.clone(), pts).unwrap();
        s.pen_up = true;
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&s, layer_core::color::RgbSpace::Srgb, &mut dabs);
        dabs
    };

    let run_over_blue = |mut brush: BrushSnapshot| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut base = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
        base.diameter = 96.0;
        base.opacity = 1.0;
        base.hardness = 1.0;
        base.grain = None;
        base.rendering.accumulation = layer_core::BrushAccumulation::Flow;
        base.color_rgba_linear = [0.0, 0.0, 1.0, 1.0];
        let base_dabs = make_stroke_dabs(&base, 24.0, 32.0, 32.0, 4, 1);
        let base_style = DabStyle::for_brush(&base, StrokeTool::Brush);
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &base_dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, base_dabs.len() as u32, base_style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        brush.diameter = 24.0;
        brush.opacity = 1.0;
        brush.hardness = 1.0;
        brush.spacing = 0.15;
        brush.grain = None;
        brush.rendering.accumulation = layer_core::BrushAccumulation::Flow;
        let dabs = make_stroke_dabs(&brush, 28.0, 108.0, 32.0, 18, 2);
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        assert!(style.is_stamp());
        let dabs = if style.stamp_wet_mix() {
            layer_render::stamp_expand_wet_dabs(&style, &dabs, &mut None)
        } else {
            dabs
        };
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(&mut r)
    };

    let px = |buf: &[[f32; 4]], x: usize, y: usize| {
        let p = buf[y * extent[0] as usize + x];
        let a = p[3].clamp(0.0, 1.0);
        let unp = if a > 1e-5 { [p[0] / a, p[1] / a, p[2] / a] } else { [0.0; 3] };
        let to_u8 = |v: f32| (RgbSpace::Srgb.encode(f64::from(v)).clamp(0.0, 1.0) * 255.0).round() as u8;
        [to_u8(unp[0]), to_u8(unp[1]), to_u8(unp[2]), (a * 255.0).round() as u8]
    };

    let mut pull_only = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    pull_only.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    pull_only.wet_mix = BrushWetMix { dilution: 1.0, charge: 0.0, attack: 0.0, pull: 0.85, ..Default::default() };
    let pulled = run_over_blue(pull_only);
    let dragged = px(&pulled, 88, 32);
    assert!(dragged[3] > 60 && dragged[2] > dragged[0].saturating_add(50), "expected blue paint dragged past boundary, got {dragged:?}");

    let mut paint_mix = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    paint_mix.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    paint_mix.wet_mix = BrushWetMix { dilution: 0.5, pull: 0.5, mix_space: ColorMixSpace::Paint, ..Default::default() };
    let mixed_px = run_over_blue(paint_mix);
    let green = px(&mixed_px, 44, 32);
    assert!(green[1] > green[0].saturating_add(25) && green[1] > green[2].saturating_add(10), "Paint mix of yellow over blue must be green, got {green:?}");

    let mut depleting = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    depleting.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
    depleting.wet_mix = BrushWetMix { dilution: 0.35, charge: 1.0, charge_depletion: 1.0, pull: 0.0, ..Default::default() };
    let mut steady = depleting.clone();
    steady.wet_mix.charge_depletion = 0.0;
    let depl_px = run_over_blue(depleting);
    let steady_px = run_over_blue(steady);
    let far_depl = px(&depl_px, 102, 32);
    let far_steady = px(&steady_px, 102, 32);
    assert!(far_steady[3] > far_depl[3].saturating_add(40), "Paint fade must deplete paint along stroke: steady={far_steady:?} depl={far_depl:?}");

    let mut sharp = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    sharp.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    sharp.wet_mix = BrushWetMix { dilution: 0.6, pull: 0.8, blur: 0.0, ..Default::default() };
    let mut blurred = sharp.clone();
    blurred.wet_mix.blur = 0.9;
    let sharp_px = run_over_blue(sharp);
    let blur_px = run_over_blue(blurred);
    assert_ne!(sharp_px, blur_px, "Blur must visibly soften carried reservoir paint");

    let dry = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    assert!(!dry.mixes_stamp_paint());
    assert_eq!(run_over_blue(dry.clone()), run_over_blue(dry));
}

fn wet_stroke_dabs(brush: &layer_core::BrushSnapshot, target: SourceTarget, x0: f32, x1: f32, y: f32) -> Vec<Dab> {
    let steps = ((x1 - x0) / 2.0).ceil() as usize;
    let points: Vec<layer_core::StrokePoint> = (0..=steps)
        .map(|i| layer_core::StrokePoint {
            position: Point { x: x0 + (x1 - x0) * i as f32 / steps as f32, y },
            pressure: 1.0,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: i as u32 * 4_000,
        })
        .collect();
    let mut stroke = layer_core::Stroke::new(StrokeId(7), target, StrokeTool::Brush, brush.clone(), points).unwrap();
    stroke.pen_up = true;
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let style = DabStyle::for_brush(brush, StrokeTool::Brush);
    if style.stamp_wet_mix() {
        layer_render::stamp_expand_wet_dabs(&style, &dabs, &mut None)
    } else {
        dabs
    }
}

#[test]
fn a_paint_blender_drags_red_into_blue_without_inventing_orange() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};
    let extent = [160u32, 64u32];
    let mut doc = paint_document(extent, "paint-blend-hue");
    let halves = rgba8_source(extent, |x, _| if x < 64 { [200, 60, 50, 255] } else { [40, 90, 170, 255] });
    paint_mut(&mut doc).base = Some(PaintBase::new(halves.into()));
    let tid = target(&doc);
    let smeared = |mix_space: ColorMixSpace| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 24.0;
        brush.opacity = 1.0;
        brush.hardness = 1.0;
        brush.spacing = 0.03;
        brush.grain = None;
        brush.mappings = Arc::from([]);
        brush.rendering.accumulation = BrushAccumulation::Flow;
        brush.wet_mix = BrushWetMix { dilution: 1.0, charge: 0.0, attack: 0.0, pull: 0.9, mix_space, ..Default::default() };
        let dabs = wet_stroke_dabs(&brush, tid, 24.0, 140.0, 32.0);
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let pixels = canonical_pixels(&mut r);
        (64..140).map(|x| pixels[32 * extent[0] as usize + x]).map(|p| p[2] / p[3].max(1e-5)).fold(f32::INFINITY, f32::min)
    };
    for mix_space in ColorMixSpace::ALL {
        let least_blue = smeared(mix_space);
        assert!(least_blue > 0.02, "{mix_space:?}: red dragged into blue must keep at least red's blue, got {least_blue}");
    }
}

#[test]
fn a_paint_mixing_reservoir_blur_turns_a_blue_and_yellow_edge_green() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};
    let extent = [160u32, 64u32];
    let mut doc = paint_document(extent, "paint-blur-edge");
    let halves = rgba8_source(extent, |_, y| if y < 32 { [0x00, 0x21, 0x85, 255] } else { [0xfc, 0xd2, 0x00, 255] });
    paint_mut(&mut doc).base = Some(PaintBase::new(halves.into()));
    let tid = target(&doc);
    let greens = |mix_space: ColorMixSpace| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 32.0;
        brush.opacity = 1.0;
        brush.hardness = 1.0;
        brush.spacing = 0.03;
        brush.grain = None;
        brush.mappings = Arc::from([]);
        brush.rendering.accumulation = BrushAccumulation::Flow;
        brush.wet_mix = BrushWetMix { dilution: 1.0, charge: 0.0, attack: 0.0, pull: 0.9, blur: 1.0, mix_space, ..Default::default() };
        let dabs = wet_stroke_dabs(&brush, tid, 24.0, 140.0, 32.0);
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(&mut r).iter().filter(|p| p[3] > 0.5 && p[1] > 1.5 * p[0] && p[1] > 1.5 * p[2]).count()
    };
    let (paint, linear) = (greens(ColorMixSpace::Paint), greens(ColorMixSpace::LinearRgb));
    assert!(paint >= 50 && linear == 0, "blurring blue into yellow makes green only in Paint: Paint {paint}, Linear light {linear}");
}

#[test]
fn full_attack_lays_full_paint_at_light_pressure() {
    use layer_core::BrushWetMix;
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.wet_mix = BrushWetMix { charge_depletion: 0.5, attack: 1.0, ..Default::default() };
    assert!(brush.wet_mix.is_active());
    let mut dab = make_dab([32.0, 32.0], 8.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    dab.contact = [0.2, 0.0, 0.0, 1.0];
    dab.material = [0.0, 0.0, 1.0, 0.0];
    let light = stamp_wet_dab_factors(&DabStyle::for_brush(&brush, StrokeTool::Brush), &dab, 0, f32::INFINITY);
    assert!(light.empty_alpha > 0.99 && light.fresh > 0.99, "full attack must not thin light strokes: {light:?}");

    brush.wet_mix.attack = 0.5;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let soft = stamp_wet_dab_factors(&style, &dab, 0, f32::INFINITY);
    dab.contact[0] = 1.0;
    let firm = stamp_wet_dab_factors(&style, &dab, 0, f32::INFINITY);
    assert!(firm.empty_alpha > soft.empty_alpha + 0.1, "partial attack keeps its pressure response: light={soft:?} firm={firm:?}");
}

#[test]
fn covering_power_changes_only_what_is_laid_over_paint() {
    use layer_core::BrushWetMix;
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    let mut dab = make_dab([32.0, 32.0], 8.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    dab.material = [0.0, 0.4, 0.5, 0.0];
    let mut factors = |over_paint| {
        brush.wet_mix = BrushWetMix { charge: 0.5, pull: 0.4, over_paint, ..Default::default() };
        stamp_wet_dab_factors(&DabStyle::for_brush(&brush, StrokeTool::Brush), &dab, 0, f32::INFINITY)
    };
    let (none, less, same, more, full) = (factors(-1.0), factors(-0.5), factors(0.0), factors(0.5), factors(1.0));
    for f in [&none, &less, &more, &full] {
        assert_eq!((f.fresh, f.empty_alpha, f.kept), (same.fresh, same.empty_alpha, same.kept), "clear canvas and what the brush picks up stay the same");
    }
    let holds = [&none, &less, &same, &more, &full].map(|f| f.hold);
    assert!(holds.is_sorted_by(|a, b| a > b), "each step covers more: {holds:?}");
}

#[test]
fn a_wet_exchange_over_a_distance_does_not_depend_on_how_it_is_split() {
    let exchange = |load: f32, canvas: f32, paint: f32, displaced: f32, (fresh, kept): (f32, f32)| {
        let fresh = fresh * (1.0 - displaced);
        kept * load + (1.0 - kept - fresh) * canvas + fresh * paint
    };
    for (fresh, pull) in [(0.48, 0.25), (0.2, 0.9), (0.6, 0.0), (0.05, 0.99), (0.0, 0.7)] {
        let whole = binning::wet_exchange(fresh, pull, 1.0);
        let hold = (1.0 - fresh) * pull;
        for (parts, displaced) in [2u32, 8].into_iter().flat_map(|parts| [(parts, 0.0), (parts, hold), (parts, 0.5 * hold)]) {
            let part = binning::wet_exchange(fresh, pull, 1.0 / parts as f32);
            for (load, canvas, paint) in [(0.0, 0.0, 1.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)] {
                let split = (0..parts).fold(load, |l, _| exchange(l, canvas, paint, displaced, part));
                let once = exchange(load, canvas, paint, displaced, whole);
                assert!((split - once).abs() < 1e-5, "fresh={fresh} pull={pull} displaced={displaced}: {parts} steps give {split}, one gives {once}");
            }
        }
        let (once, split) = (binning::wet_unevened(1.0, pull, 0.4), (0..8).fold(1.0, |before, _| binning::wet_unevened(before, pull, 0.05)));
        assert!((once - split).abs() < 1e-5, "evening out a load over eight short steps must equal one long one: {split}, {once}");
        let long = binning::wet_exchange(fresh, pull, 2.0);
        let twice = (0..2).fold(0.0, |l, _| exchange(l, 0.0, 1.0, 0.0, whole));
        assert!((exchange(0.0, 0.0, 1.0, 0.0, long) - twice).abs() < 1e-5, "a long step must equal its whole steps");
        assert_eq!(binning::wet_exchange(fresh, pull, 0.0), (0.0, 1.0), "a brush that has not moved keeps its load");
    }
}

#[test]
fn a_wet_stamp_at_high_pull_takes_more_of_the_paint_it_crosses_than_at_low_pull_at_any_contact() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};
    let extent = [192u32, 64u32];
    let mut doc = paint_document(extent, "weak-contact-pickup");
    let bands = rgba8_source(extent, |x, _| match x { 0..64 => [255, 255, 0, 255], 64..128 => [0, 0, 255, 255], _ => [0; 4] });
    paint_mut(&mut doc).base = Some(PaintBase::new(bands.into()));
    let tid = target(&doc);
    let crossed_share = |contact: f32, pull: f32| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let tip = AssetId::from("test:even-contact");
        let level = (contact * 255.0).round() as u8;
        r.prepare_asset(&tip, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &[level; 32 * 32] }).unwrap();
        let mut brush = wet_test_brush(BrushWetMix { dilution: 0.0, pull, attack: 1.0, charge: 1.0, mix_space: ColorMixSpace::LinearRgb, ..Default::default() }, BrushAccumulation::Flow);
        brush.tip = BrushTip::Mask(tip);
        let coloured = |x: f32, distance: f32, color: [f32; 4]| Dab { color_rgba_linear: color, ..wet_test_dab(x, distance, pull, 1.0) };
        let dabs = [coloured(32.0, 0.0, [1.0, 1.0, 0.0, 1.0]), coloured(96.0, 0.4, [1.0, 0.0, 0.0, 1.0]), coloured(160.0, 0.4, [1.0, 0.0, 0.0, 1.0])];
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let p = canonical_pixels(&mut r)[32 * extent[0] as usize + 160];
        let [fresh_red, donor_blue] = [p[0] - p[1], p[2]].map(|c| c / p[3]);
        donor_blue / (donor_blue + fresh_red)
    };
    for contact in [0.1, 0.5, 1.0] {
        let shares = [0.7, 0.85, 1.0].map(|pull| crossed_share(contact, pull));
        assert!(shares[1] > shares[0] && shares[2] > shares[0], "contact {contact}: more pull must take more of the crossed paint into what the brush replaces: {shares:?}");
    }
}

#[test]
fn a_wet_stamp_mix_changes_continuously_as_its_paint_feed_runs_out() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};
    let extent = [128u32, 64u32];
    let [light, dark] = [0.9f64, 0.1].map(|v| (RgbSpace::Srgb.encode(v) * 255.0).round() as u8);
    let mut doc = paint_document(extent, "feed-runs-out");
    paint_mut(&mut doc).base = Some(PaintBase::new(rgba8_source(extent, |x, _| if x < 64 { [light, light, light, 255] } else { [dark, dark, dark, 255] }).into()));
    let tid = target(&doc);
    let brush = wet_test_brush(BrushWetMix { dilution: 0.0, pull: 0.8, attack: 1.0, charge: 1.0, mix_space: ColorMixSpace::Paint, ..Default::default() }, BrushAccumulation::Flow);
    let paint = |deposits: &[f32]| {
        let dabs: Vec<Dab> = deposits
            .iter()
            .enumerate()
            .map(|(i, &deposit)| Dab { color_rgba_linear: [0.9, 0.9, 0.9, 1.0], ..wet_test_dab(40.0 + 19.2 * i as f32, 0.4 * i as f32, 0.8, deposit) })
            .collect();
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(&mut r)
    };
    let level = |c: f32| RgbSpace::Srgb.encode(f64::from(c)) as f32 * 255.0;
    let levels_apart = |a: &[[f32; 4]], b: &[[f32; 4]]| a.iter().zip(b).flat_map(|(p, q)| (0..3).map(move |c| (level(p[c]) - level(q[c])).abs()).chain([(p[3] - q[3]).abs() * 255.0])).fold(0.0f32, f32::max);
    let at_mixed = |pixels: Vec<[f32; 4]>| vec![pixels[32 * 128 + 70]];
    let [empty, trace] = [0.0, 1e-4].map(|deposit| at_mixed(paint(&[0.0, deposit])));
    assert!(levels_apart(&empty, &trace) < 1.5, "a trace of paint must not change how the load mixes: empty {empty:?}, trace {trace:?}");
    let [runs_dry, nearly_dry] = [0.0, 1e-4].map(|low| paint(&[1.0, 1.0, low, low, 1.0]));
    assert!(levels_apart(&runs_dry, &nearly_dry) < 1.5, "a stroke whose feed drops to nothing and returns must match one that nearly runs dry within rounding: {} levels", levels_apart(&runs_dry, &nearly_dry));
}

#[test]
fn wet_stamp_drags_canvas_color_by_distance_not_dab_spacing() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::BrushWetMix;
    let extent = [160u32, 64u32];
    let mut doc = paint_document(extent, "wet-drag-distance");
    let half_blue = rgba8_source(extent, |x, _| if x < 64 { [0, 0, 255, 255] } else { [0, 0, 0, 0] });
    paint_mut(&mut doc).base = Some(PaintBase::new(half_blue.into()));
    let tid = target(&doc);
    let dragged_blue = |spacing: f32, wet_mix: BrushWetMix, accumulation: BrushAccumulation, mapping: Option<layer_core::BrushMapping>| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 16.0;
        brush.opacity = 1.0;
        brush.hardness = 1.0;
        brush.spacing = spacing;
        brush.grain = None;
        brush.mappings = Arc::from(mapping.as_slice());
        brush.rendering.accumulation = accumulation;
        brush.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
        brush.wet_mix = wet_mix;
        let dabs = wet_stroke_dabs(&brush, tid, 16.0, 140.0, 32.0);
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let pixels = canonical_pixels(&mut r);
        (0..extent[0] as usize).map(|x| pixels[32 * extent[0] as usize + x]).map(|p| p[2] / p[3].max(1e-5)).collect::<Vec<_>>()
    };
    let thin = BrushWetMix { dilution: 0.6, pull: 0.9, ..Default::default() };
    let dense = dragged_blue(0.08, thin, BrushAccumulation::Flow, None)[80];
    let sparse = dragged_blue(0.3, thin, BrushAccumulation::Flow, None)[80];
    assert!(dense > 0.15 && sparse > 0.15, "blue must carry a brush width past its edge: dense={dense} sparse={sparse}");
    assert!((dense - sparse).abs() < 0.08, "drag length must not depend on spacing: dense={dense} sparse={sparse}");
    let loaded = BrushWetMix { dilution: 0.4, pull: 0.25, attack: 1.0, charge: 1.0, ..Default::default() };
    let reach = |spacing: f32| dragged_blue(spacing, loaded, BrushAccumulation::Uniform, None).iter().rposition(|&blue| blue >= 0.005).unwrap_or(0);
    let (dense, sparse) = (reach(0.05), reach(0.4));
    assert!(dense > 64 && dense.abs_diff(sparse) <= 8, "a loaded brush must drag blue as far over clear canvas at any spacing: dense={dense} sparse={sparse}");
    let no_pull = layer_core::BrushMapping {
        target: layer_core::BrushTarget::Pull,
        combine: layer_core::BrushCombine::Replace,
        output_scale: 0.0,
        output_bias: 0.0,
        ..layer_core::BrushMapping::pressure_size()
    };
    let mapped = dragged_blue(0.08, thin, BrushAccumulation::Flow, Some(no_pull))[80];
    assert!(mapped < 0.05, "a pressure mapping that zeroes pull must stop the drag: {mapped}");
}

#[test]
fn picked_up_paint_keeps_to_its_side_while_the_tip_turns_and_flips() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushMapping, BrushSensor, BrushTarget, BrushWetMix};
    use DefaultBrushPreset::{AcrylicRound, AllaPrima, BristleDab, CoffeeGouacheWash, Paintbrush, Scrub, TeaGouacheWash};
    let extent = [320u32, 160u32];
    let mut doc = paint_document(extent, "sided-load");
    let halves = rgba8_source(extent, |_, y| if y < 80 { [0, 255, 255, 255] } else { [255, 255, 0, 255] });
    paint_mut(&mut doc).base = Some(PaintBase::new(halves.into()));
    let tid = target(&doc);
    let mut random_angle = default_brush(Paintbrush);
    random_angle.aspect = 0.5;
    random_angle.grain = None;
    random_angle.wet_mix = BrushWetMix { dilution: 0.5, pull: 0.9, ..Default::default() };
    random_angle.mappings = Arc::from([BrushMapping {
        sensor: BrushSensor::Random,
        target: BrushTarget::Rotation,
        combine: layer_core::BrushCombine::Add,
        output_scale: std::f32::consts::TAU,
        output_bias: 0.0,
        ..BrushMapping::pressure_size()
    }]);
    let stock = [Scrub, AcrylicRound, AllaPrima, TeaGouacheWash, CoffeeGouacheWash, BristleDab].map(|preset| (format!("{preset:?}"), default_brush(preset)));
    for (name, mut brush) in stock.into_iter().chain([("Random angle".to_owned(), random_angle)]) {
        brush.diameter = 64.0;
        brush.color_rgba_linear = [0.0, 1.0, 1.0, 1.0];
        let dabs = wet_stroke_dabs(&brush, tid, 40.0, 280.0, 80.0);
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let pixels = canonical_pixels(&mut r);
        let mean = |channel: usize, rows: std::ops::Range<usize>| {
            let count = (rows.len() * 140) as f32;
            rows.flat_map(|y| (120..260).map(move |x| y * extent[0] as usize + x)).map(|i| pixels[i][channel]).sum::<f32>() / count
        };
        let (clean, yellow, blue) = (mean(2, 54..68), mean(0, 84..94), mean(2, 84..94));
        assert!(clean > 0.96, "{name} carries yellow to the side that never touched it: {clean} of the blue is left");
        assert!(yellow < 0.9 && blue < 0.9, "{name} mixes where it does touch: {yellow} yellow, {blue} blue");
    }
}

#[test]
fn an_averaged_wet_load_evens_out_by_distance_not_dab_spacing() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};
    let extent = [160u32, 64u32];
    let mut doc = paint_document(extent, "averaged-load");
    let halves = rgba8_source(extent, |x, y| match (x < 64, y < 32) { (false, _) => [0; 4], (_, true) => [0, 0, 255, 255], _ => [255, 255, 0, 255] });
    paint_mut(&mut doc).base = Some(PaintBase::new(halves.into()));
    let tid = target(&doc);
    let split = |spacing: f32, average: f32| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut brush = wet_test_brush(BrushWetMix { dilution: 1.0, charge: 0.0, attack: 0.0, pull: 0.95, average, mix_space: ColorMixSpace::LinearRgb, ..Default::default() }, BrushAccumulation::Flow);
        brush.diameter = 24.0;
        brush.spacing = spacing;
        let dabs = wet_stroke_dabs(&brush, tid, 24.0, 140.0, 32.0);
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let work = layer_render::stamp_wet_work(&style, &dabs, extent, 0, None).1;
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let pixels = canonical_pixels(&mut r);
        let blue = |y: usize| { let p = pixels[y * extent[0] as usize + 90]; p[2] / p[3].max(1e-5) };
        (blue(26) - blue(38), work)
    };
    let ((kept, plain_work), (full, averaged_work)) = (split(0.05, 0.0), split(0.05, 1.0));
    assert!(averaged_work > plain_work, "averaging must count toward a frame's stamp work: {averaged_work}, plain {plain_work}");
    assert!(kept > 0.9 && full.abs() < 0.05, "a load keeps its two colours unless it is averaged: kept {kept}, averaged {full}");
    let (dense, sparse) = (split(0.05, 0.05).0, split(0.4, 0.05).0);
    assert!(dense > 0.1 && dense < 0.8 * kept, "partial averaging must leave part of the difference: {dense} of {kept}");
    assert!((dense - sparse).abs() < 0.08, "averaging must follow distance, not spacing: dense {dense}, sparse {sparse}");
}

#[test]
fn a_loaded_oil_stamp_carries_a_wet_colour_it_crosses_onto_the_paper_past_it() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    const DIAMETER: f32 = 32.0;
    const PATCH: std::ops::Range<u32> = 64..96;
    let extent = [320u32, 64u32];
    let ochre = [230u8, 190, 50].map(|c| RgbSpace::Srgb.decode(f64::from(c) / 255.) as f32);
    let stroke = |preset: DefaultBrushPreset, donor: Option<[u8; 4]>| {
        let mut doc = paint_document(extent, "oil-carry");
        if let Some(donor) = donor {
            paint_mut(&mut doc).base = Some(PaintBase::new(rgba8_source(extent, |x, _| if PATCH.contains(&x) { donor } else { [0; 4] }).into()));
        }
        let tid = target(&doc);
        let mut brush = default_brush(preset);
        brush.second_brush = None;
        brush.diameter = DIAMETER;
        brush.color_rgba_linear = [ochre[0], ochre[1], ochre[2], 1.0];
        let dabs = wet_stroke_dabs(&brush, tid, 16.0, 300.0, 32.0);
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        assert!(style.stamp_wet_mix() && style.wet_mix.mix_space == layer_core::ColorMixSpace::Paint && brush.wet_mix.charge == 1.0, "{preset:?}");
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(&mut r)
    };
    let band = |pixels: &[[f32; 4]], from: f32, to: f32| {
        let xs = (PATCH.end as f32 + from * DIAMETER) as usize..(PATCH.end as f32 + to * DIAMETER) as usize;
        let mut sum = [0.0f32; 4];
        for y in 28..36 {
            for p in &pixels[y * extent[0] as usize..][xs.clone()] {
                for c in 0..4 { sum[c] += p[c]; }
            }
        }
        let straight = [0, 1, 2].map(|c| RgbSpace::Srgb.encode(f64::from(sum[c] / sum[3].max(1e-6))) as f32 * 255.0);
        [straight[0], straight[1], straight[2], sum[3] / (8 * xs.len()) as f32]
    };
    let ochre_levels = ochre.map(|c| RgbSpace::Srgb.encode(f64::from(c)) as f32 * 255.0);
    let windows = [(0.1, 0.65), (0.65, 1.25), (1.25, 2.0), (2.0, 5.0)];
    let measured = [DefaultBrushPreset::HogFlat, DefaultBrushPreset::AllaPrima, DefaultBrushPreset::Mongoose].map(|preset| {
        let [clean, red, blue] = [None, Some([255, 0, 0, 255]), Some([0, 0, 255, 255])].map(|donor| stroke(preset, donor));
        (preset, windows.map(|(from, to)| [&clean, &red, &blue].map(|pixels| band(pixels, from, to))))
    });
    for (preset, bands) in measured {
        let red_lead = bands.map(|[_, r, b]| r[0] - b[0]);
        for ((from, to), [c, r, b]) in windows.into_iter().zip(bands) {
            assert!(c[3] > 0.85 && (0..3).all(|i| (c[i] - ochre_levels[i]).abs() < 3.0), "{preset:?}: a clean stroke must lay its own colour at full cover {from}-{to} D past the patch: {c:?}");
            assert!((r[3] - c[3]).abs() < 0.02 && (b[3] - c[3]).abs() < 0.02, "{preset:?}: paint crossed must not thin the cover {from}-{to} D past it: clean {c:?}, red {r:?}, blue {b:?}");
        }
        assert!(red_lead[0] >= 10.0, "{preset:?}: red crossed must tint the paper just past it apart from blue crossed: {red_lead:?}");
        assert!(red_lead[3] < red_lead.into_iter().fold(0.0, f32::max), "{preset:?}: a crossed tint must fade along the stroke: {red_lead:?}");
    }
}

fn stamp_line_alpha(style: &DabStyle, diameter: f32, from: [f32; 2], to: [f32; 2]) -> Vec<f32> {
    let extent = [64u32, 64u32];
    let doc = paint_document(extent, "hairline");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    if let BrushTip::Mask(id) = &style.tip {
        let bytes = [255u8; 32 * 32];
        r.prepare_asset(id, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &bytes }).unwrap();
    }
    let steps = (((to[0] - from[0]).hypot(to[1] - from[1])) / 0.25).ceil() as usize;
    let dabs: Vec<Dab> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            make_dab([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t], diameter * 0.5, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0)
        })
        .collect();
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &dabs,
            dab_batches: &[make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    canonical_pixels(&mut r).iter().map(|p| p[3]).collect()
}

#[test]
fn a_thin_line_lays_the_same_ink_wherever_it_falls() {
    for tip in [BrushTip::AnalyticEllipse, BrushTip::Mask(AssetId::from("test:hairline-solid"))] {
        let analytic = tip == BrushTip::AnalyticEllipse;
        for rule in [BrushAccumulation::Max, BrushAccumulation::Uniform] {
            let mut style = stamp_style(rule, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            style.tip = tip.clone();
            for diameter in [0.5f32, 1.0, 1.5, 2.0] {
                let ink = if analytic { diameter.min(1.0) } else { diameter };
                for (x, y) in [(8.0, 32.0), (8.0, 32.25), (8.0, 32.5), (8.125, 32.5)] {
                    let alpha = stamp_line_alpha(&style, diameter, [x, y], [x + 48.0, y]);
                    let column: f32 = (24..40).map(|row| alpha[row * 64 + 32]).sum();
                    let most = if rule == BrushAccumulation::Max { ink } else { 2.0 * ink };
                    assert!(
                        column > 0.875 * ink - 0.06 && column < most + 0.06,
                        "{tip:?} {rule:?} {diameter} px line from ({x}, {y}) must lay {ink} of a pixel per column, less at most an eighth between dabs, got {column}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_image_tip_lays_the_same_ink_either_side_of_its_smallest_image_size() {
    let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.tip = BrushTip::Mask(AssetId::from("test:hairline-solid"));
    let column = |diameter: f32| -> f32 {
        let alpha = stamp_line_alpha(&style, diameter, [8.0, 32.0], [56.0, 32.0]);
        (24..40).map(|row| alpha[row * 64 + 32]).sum()
    };
    let (drawn, sampled) = (column(2.0), column(2.001));
    assert!((drawn - sampled).abs() < 0.1, "a 2 px line drawn as a shape lays {drawn} where its image laid {sampled}");
}

#[test]
fn each_image_of_a_tip_array_keeps_its_strength_at_one_pixel() {
    let extent = [64u32, 32u32];
    let doc = paint_document(extent, "hairline-array");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (full, faint) = (AssetId::from("test:hairline-full"), AssetId::from("test:hairline-faint"));
    for (id, byte) in [(&full, 255u8), (&faint, 64u8)] {
        let bytes = [byte; 32 * 32];
        r.prepare_asset(id, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &bytes }).unwrap();
    }
    let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.tip = BrushTip::Masks { assets: Arc::from([full, faint]), order: layer_core::BrushTipOrder::Repeat };
    let mut d0 = make_dab([16.5, 16.5], 0.5, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    d0.previous[3] = 0.0;
    let mut d1 = make_dab([48.5, 16.5], 0.5, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    d1.previous[3] = 1.0;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[d0, d1],
            dab_batches: &[make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, 2, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    let (a, b) = (pixel_at(&px, extent[0], 16, 16)[3], pixel_at(&px, extent[0], 48, 16)[3]);
    let expected = 64.0 / 255.0 / std::f32::consts::FRAC_PI_4;
    assert!((a - 1.0).abs() < 0.02 && (b - expected).abs() < 0.03, "image 0 lays 1 and image 1 lays {expected}, got {a} and {b}");
}

#[test]
fn a_thin_dab_beside_a_page_edge_paints_without_the_next_page() {
    let extent = [512u32, 256u32];
    let doc = paint_document(extent, "hairline-page");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dab = make_dab([254.5, 64.5], 0.25, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let alpha = pixel_at(&canonical_pixels(&mut r), extent[0], 254, 64)[3];
    assert!((alpha - 0.5).abs() < 0.02, "a 0.5 px dab lays half its ink, got {alpha}");
}

#[test]
fn a_one_pixel_aliased_line_is_solid_and_unbroken() {
    let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.rendering.anti_aliasing = false;
    for (from, to) in [
        ([8.0, 32.0], [56.0, 32.0]),
        ([8.0, 32.7], [56.0, 32.7]),
        ([8.0, 20.0], [56.0, 44.0]),
        ([8.0, 8.0], [56.0, 56.0]),
        ([8.0, 8.5], [56.0, 56.5]),
    ] {
        let alpha = stamp_line_alpha(&style, 1.0, from, to);
        let widest = if from[1] == to[1] { 1 } else { 2 };
        let mut last: Option<(usize, usize)> = None;
        for x in 10..54 {
            let rows: Vec<usize> = (0..64).filter(|&y| alpha[y * 64 + x] > 0.0).collect();
            assert!(
                !rows.is_empty() && rows.len() <= widest && rows[rows.len() - 1] - rows[0] + 1 == rows.len() && rows.iter().all(|&y| alpha[y * 64 + x] > 0.99),
                "line {from:?}->{to:?} column {x} must hold at most {widest} adjacent solid pixels, got rows {rows:?}"
            );
            let (top, bottom) = (rows[0], rows[rows.len() - 1]);
            assert!(last.is_none_or(|(t, b)| top <= b + 1 && bottom + 1 >= t), "line {from:?}->{to:?} must stay connected at column {x}");
            last = Some((top, bottom));
        }
    }
}

#[test]
fn a_sub_pixel_stamp_with_a_tiny_flow_still_marks_float_artwork() {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dab = make_dab([32.5, 32.5], 0.025, [0.0, 0.0, 0.0, 1.0], 0.0001, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let p = canonical_pixels(&mut r)[32 * 64 + 32];
    assert!((p[3] - 0.000005).abs() < 0.000002, "a 0.05 px dab at 0.0001 flow lays a twentieth of its flow, got {p:?}");
}

fn wet_tap_over_a_dark_pixel(at: [f32; 2]) -> [f32; 4] {
    use layer_core::BrushWetMix;
    let extent = [64u32, 64u32];
    let doc = paint_document(extent, "wet-hairline");
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let ground = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let mut speck = ground.clone();
    speck.rendering.anti_aliasing = false;
    let white = make_dab([32.0, 32.0], 64.0, [1.0; 4], 1.0, 1.0);
    let black = make_dab([32.5, 32.5], 0.5, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    for (id, dab, style) in [(1, white, ground), (2, black, speck)] {
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: id == 1,
                dabs: &[dab],
                dab_batches: &[make_batch(tid, id, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
    }
    let mut brush = wet_test_brush(BrushWetMix { dilution: 1.0, pull: 0.0, attack: 1.0, charge: 1.0, ..Default::default() }, BrushAccumulation::Flow);
    brush.rendering.anti_aliasing = false;
    let mut tap = make_dab(at, 0.5, [1.0; 4], 1.0, 1.0);
    tap.contact = [1.0, 0.0, 0.0, 1.0];
    tap.dilution = brush.wet_mix.dilution;
    tap.material = [0.0, 0.0, 1.0, 0.0];
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[tap],
            dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    canonical_pixels(&mut r)[32 * 64 + 32]
}

#[test]
fn an_aliased_one_pixel_wet_tap_picks_up_the_pixel_it_paints() {
    let centred = wet_tap_over_a_dark_pixel([32.5, 32.5]);
    let cornered = wet_tap_over_a_dark_pixel([32.0, 32.0]);
    assert!(
        centred.iter().zip(&cornered).all(|(a, b)| (a - b).abs() < 0.01),
        "taps that land on the same pixel must pick up and lay the same paint: centred {centred:?}, at the corner {cornered:?}"
    );
}

fn stamp_preview_readback(r: &mut WgpuRasterizer, request: BrushStampRequest, id: u64) -> layer_render::ReadbackImage {
    let deadline = Instant::now() + Duration::from_secs(if crate::software_adapter_tests() { 180 } else { 15 });
    while !r.request_brush_stamp(id, &request).unwrap() {
        assert!(Instant::now() < deadline, "preview request timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
    loop {
        if let Some(result) = r.take_brush_stamp() {
            break result.unwrap();
        }
        assert!(Instant::now() < deadline, "preview readback timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn stamp_preview_alpha(r: &mut WgpuRasterizer, style: DabStyle, dabs: Vec<Dab>, id: u64) -> Vec<u8> {
    let request = layer_render::BrushStampRequest {
        style,
        dabs,
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 16.0, y: 16.0 } },
        shape_strength: None,
        size: [64, 64],
        colored_ground: None,
        pad: false,
    };
    let image = stamp_preview_readback(r, request, id);
    let channels = (image.stride / image.width).max(1) as usize;
    (0..image.height as usize)
        .flat_map(|y| (0..image.width as usize).map(move |x| (y, x)))
        .map(|(y, x)| image.bytes[y * image.stride as usize + x * channels + channels - 1])
        .collect()
}

#[test]
fn wet_and_dry_previews_widen_a_hairline_in_document_pixels() {
    use layer_core::BrushWetMix;
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let dab = make_dab([8.125, 8.125], 0.25, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    let mut brush = wet_test_brush(BrushWetMix { dilution: 0.0, pull: 0.5, attack: 1.0, charge: 1.0, ..Default::default() }, BrushAccumulation::Max);
    brush.color_rgba_linear = [0.0, 0.0, 0.0, 1.0];
    let wet = stamp_preview_alpha(&mut r, DabStyle::for_brush(&brush, StrokeTool::Brush), vec![dab], 1)[32 * 64 + 32];
    let dry = stamp_preview_alpha(&mut r, stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal), vec![dab], 2)[32 * 64 + 32];
    assert!(dry.abs_diff(128) <= 16 && wet.abs_diff(dry) <= 16, "a half-pixel dab previews at half strength, dry {dry} wet {wet}");
}

fn tilted_dab(x: f32, color: [f32; 4]) -> Dab {
    let mut dab = make_dab([x, 32.0], 16.0, color, 1.0, 1.0);
    dab.previous_contact = [-0.75, 0.0, 0.0, 32.0];
    dab
}

#[test]
fn a_tilted_stamp_fades_away_from_the_pen() {
    let extent = [128u32, 64u32];
    let fade = |row: &[f32], center: usize| (row[center - 14], row[center + 14]);
    for blend in [BrushBlendMode::Normal, BrushBlendMode::Multiply] {
        let doc = paint_document(extent, "tilt-fade");
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, blend);
        let dabs = [tilted_dab(32.0, [0.0, 0.0, 0.0, 1.0]), tilted_dab(96.0, [0.2, 0.0, 0.0, 1.0])];
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &dabs,
                dab_batches: &[make_batch(target(&doc), 1, DabBatchKind::Persistent, true, true, 0, 2, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let row: Vec<f32> = canonical_pixels(&mut r)[32 * 128..33 * 128].iter().map(|p| p[3]).collect();
        for center in [32usize, 96] {
            let (far, near) = fade(&row, center);
            assert!(
                (far - 0.37).abs() < 0.08 && near > 0.95,
                "{blend:?}: a 0.75 tilt fade leaves 1 - 0.75 * 14/16 on the far side and full paint on the near side, got far {far} near {near}"
            );
        }
    }
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut tilted = tilted_dab(8.0, [0.0, 0.0, 0.0, 1.0]);
    tilted.center.y = 8.0;
    tilted.radii = [4.0, 4.0];
    let upright = Dab { previous_contact: [0.0, 0.0, 0.0, 8.0], ..tilted };
    let style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let mut preview = |dab: Dab, id: u64| {
        let alpha = stamp_preview_alpha(&mut r, style.clone(), vec![dab], id);
        (f32::from(alpha[32 * 64 + 22]), f32::from(alpha[32 * 64 + 42]))
    };
    let (far, near) = preview(tilted, 3);
    let (left, right) = preview(upright, 4);
    assert!(
        (far / left - 0.53).abs() < 0.08 && (near / right - 1.0).abs() < 0.03,
        "the preview fades 2.5 px of a 4 px radius to 1 - 0.75 * 2.5/4 on the far side only, got {far}/{left} and {near}/{right}"
    );
    let brush = wet_test_brush(layer_core::BrushWetMix { dilution: 0.0, pull: 0.0, attack: 1.0, charge: 1.0, ..Default::default() }, BrushAccumulation::Flow);
    let wet = |fade: f32| {
        let mut dab = wet_test_dab(64.0, 0.0, 0.0, 1.0);
        dab.previous_contact = [fade, 0.0, 0.0, 48.0];
        let pixels = wet_stamp_over(0.0, &brush, &[dab]);
        (pixels[32 * 128 + 48][3], pixels[32 * 128 + 80][3])
    };
    let ((far, near), (left, right)) = (wet(-0.75), wet(0.0));
    assert!(
        (far / left - 0.5).abs() < 0.08 && (near / right - 1.0).abs() < 0.03,
        "a wet stamp fades 16 px of a 24 px radius to 1 - 0.75 * 16/24 on the far side only, got {far}/{left} and {near}/{right}"
    );
}

#[test]
fn a_nearly_fully_diluted_wet_stamp_still_lays_its_least_opacity_over_clear_canvas() {
    use layer_core::BrushWetMix;
    let extent = [64u32, 64u32];
    let doc = paint_document(extent, "wet-diluted-tap");
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.wet_mix = BrushWetMix { dilution: 0.99998, pull: 0.5, attack: 1.0, charge: 1.0, blur: 0.0, wetness_jitter: 0.0, ..Default::default() };
    let mut dab = make_dab([32.0, 32.0], 16.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    dab.dilution = brush.wet_mix.dilution;
    dab.material = [0.0, 0.5, 1.0, 0.0];
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let p = canonical_pixels(&mut r)[32 * extent[0] as usize + 32];
    assert!((p[3] - 0.25).abs() < 0.03 && (p[0] - p[3]).abs() < 0.01 && p[1] < 0.01, "a loaded brush lays a quarter of its own red even with almost all water: {p:?}");
}

fn wet_stamp_over(base_alpha: f32, brush: &layer_core::BrushSnapshot, dabs: &[Dab]) -> Vec<[f32; 4]> {
    wet_stamp_over_base(make_dab([64.0, 32.0], 64.0, [0.0, 0.0, 0.0, 1.0], base_alpha, 1.0), DabStyle::for_brush(brush, StrokeTool::Brush), dabs)
}

fn wet_stamp_over_base(base: Dab, style: DabStyle, dabs: &[Dab]) -> Vec<[f32; 4]> {
    wet_stamp_over_layer(stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal), base, style, dabs)
}

fn wet_stamp_over_layer(base_style: DabStyle, base: Dab, style: DabStyle, dabs: &[Dab]) -> Vec<[f32; 4]> {
    wet_stamp_with(&mut WgpuRasterizer::new_native_headless(Default::default()).unwrap(), base_style, base, style, dabs)
}

fn wet_stamp_with(r: &mut WgpuRasterizer, base_style: DabStyle, base: Dab, style: DabStyle, dabs: &[Dab]) -> Vec<[f32; 4]> {
    let extent = [128u32, 64u32];
    let doc = paint_document(extent, "wet-over-base");
    let tid = target(&doc);
    submit_settled(
        r,
        FramePacket {
            reset_layers: true,
            dabs: &[base],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, base_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    submit_settled(
        r,
        FramePacket {
            dabs,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    canonical_pixels(r)
}

fn wet_test_brush(wet_mix: layer_core::BrushWetMix, accumulation: BrushAccumulation) -> layer_core::BrushSnapshot {
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.grain = None;
    brush.hardness = 1.0;
    brush.opacity = 1.0;
    brush.spacing = 0.4;
    brush.rendering.accumulation = accumulation;
    brush.color_rgba_linear = [1.0; 4];
    brush.wet_mix = layer_core::BrushWetMix { blur: 0.0, wetness_jitter: 0.0, ..wet_mix };
    brush
}

fn wet_test_dab(x: f32, distance: f32, pull: f32, deposit: f32) -> Dab {
    let mut dab = make_dab([x, 32.0], 24.0, [1.0; 4], 1.0, 1.0);
    dab.contact = [1.0, 0.0, distance, 1.0];
    dab.material = [0.0, pull, deposit, 0.0];
    dab
}

#[test]
fn a_wet_edge_darkens_most_at_the_outline_and_fades_inward() {
    let extent = [128u32, 128u32];
    let doc = paint_document(extent, "tapered-edge");
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.rendering.wet_edge = 1.0;
    let dab = make_dab([64.0, 64.0], 40.0, [0.8, 0.8, 0.8, 1.0], 1.0, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    let lightness = |x: u32| { let p = pixel_at(&px, extent[0], x, 64); p[0] / p[3] };
    let paper = lightness(64);
    let darkening: Vec<f32> = (2..=15).map(|depth| 1.0 - lightness(104 - depth) / paper).collect();
    let rim = darkening[0];
    assert!(rim > 0.1, "the outline darkens: {darkening:?}");
    assert!(darkening[4] < 0.5 * rim && darkening[9] == 0.0 && darkening[13] == 0.0, "the rim fades inward: {darkening:?}");
    assert!(darkening.windows(2).all(|w| w[1] <= w[0] + 0.01 && w[0] - w[1] < 0.35 * rim), "the rim fades without a hard inner line: {darkening:?}");
}

#[test]
fn an_even_wash_at_the_alpha_cutoff_grows_no_edge_inside() {
    let extent = [128u32, 128u32];
    let interior = |edges: bool| {
        let doc = paint_document(extent, "flat-cutoff");
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.rendering.alpha_threshold = 0.5;
        if edges {
            style.rendering.wet_edge = 1.0;
        }
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[make_dab([64.0, 64.0], 50.0, [0.8, 0.8, 0.8, 1.0], 0.5, 1.0)],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64)
    };
    let (plain, edged) = (interior(false), interior(true));
    assert!(plain[3] > 0.1 && (0..4).all(|c| (plain[c] - edged[c]).abs() < 0.002), "an even wash keeps its middle: {edged:?} against {plain:?}");
}

#[test]
fn opposite_and_turned_sides_of_a_hard_dab_get_the_same_edge() {
    let extent = [128u32, 128u32];
    let doc = paint_document(extent, "symmetric-edge");
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.rendering.anti_aliasing = false;
    style.rendering.wet_edge = 1.0;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[make_dab([64.0, 64.0], 40.0, [0.8, 0.8, 0.8, 1.0], 1.0, 1.0)],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    let lightness = |x: u32, y: u32| { let p = pixel_at(&px, extent[0], x, y); p[0] / p[3] };
    for depth in 0..3u32 {
        let sides = [lightness(24 + depth, 63), lightness(103 - depth, 63), lightness(63, 24 + depth), lightness(63, 103 - depth)];
        let spread = sides.iter().fold(0.0f32, |m, &v| m.max(v)) - sides.iter().fold(1.0f32, |m, &v| m.min(v));
        assert!(spread < 0.01, "depth {depth}: {sides:?}");
    }
    assert!(lightness(24, 63) < lightness(64, 64) - 0.05, "the outline darkens");
}

#[test]
fn paper_holes_inside_a_wash_grow_no_wet_edge() {
    let extent = [128u32, 128u32];
    let doc = paint_document(extent, "holes-no-edge");
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let grain_id = AssetId::from("test:stamp-grain-holes");
    let grain_bytes: Vec<u8> = (0..32u32).flat_map(|y| (0..32u32).map(move |x| if (14..18).contains(&x) && (14..18).contains(&y) { 0 } else { 255 })).collect();
    r.prepare_asset(&grain_id, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &grain_bytes }).unwrap();
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.grain = Some(BrushGrain { depth: 1.0, texture: Some(grain_id), scale: 1.0, placement: GrainPlacement::PerStroke, ..Default::default() });
    style.rendering.wet_edge = 0.8;
    let mut dab = make_dab([64.0, 64.0], 60.0, [0.8, 0.8, 0.8, 1.0], 1.0, 1.0);
    dab.material[0] = 1.0;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    let holes = (24..104u32).flat_map(|y| (24..104u32).map(move |x| (x, y))).filter(|&(x, y)| pixel_at(&px, extent[0], x, y)[3] < 0.05).count();
    let darkest = (24..104u32)
        .flat_map(|y| (24..104u32).map(move |x| (x, y)))
        .filter(|&(x, y)| (x as f32 - 64.0).hypot(y as f32 - 64.0) < 44.0)
        .map(|(x, y)| pixel_at(&px, extent[0], x, y))
        .filter(|p| p[3] > 0.95)
        .map(|p| 1.0 - p[0] / p[3] / 0.8)
        .fold(0.0_f32, f32::max);
    assert!(holes > 16, "the paper leaves holes in the wash: {holes}");
    assert!(darkest < 0.02, "paint around a paper hole is not an edge: darkened by {darkest}");
}

#[test]
fn a_colourless_wet_stamp_fills_keeps_or_smears_clear_areas_as_chosen() {
    use layer_core::{BrushWetMix, WetTransparency};
    let paint = Dab { radii: [40.0, 40.0], ..make_dab([128.0, 32.0], 40.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0) };
    let drag = |xs: &[f32]| -> Vec<Dab> {
        xs.iter().enumerate().map(|(i, &x)| wet_test_dab(x, i as f32 * 0.25, 0.9, 0.0)).collect()
    };
    let into_paint = drag(&[40.0, 46.0, 52.0, 58.0, 64.0, 70.0, 76.0, 82.0, 88.0]);
    let into_clear = drag(&[112.0, 106.0, 100.0, 94.0, 88.0, 82.0, 76.0, 70.0, 64.0]);
    let alpha = |transparency, dabs: &[Dab], x: usize| {
        let brush = wet_test_brush(BrushWetMix { dilution: 0.0, pull: 0.9, attack: 1.0, charge: 1.0, transparency, ..Default::default() }, BrushAccumulation::Flow);
        wet_stamp_over_base(paint, DabStyle::for_brush(&brush, StrokeTool::Brush), dabs)[32 * 128 + x][3]
    };
    let painted = [WetTransparency::Fill, WetTransparency::Keep, WetTransparency::Smear].map(|t| alpha(t, &into_paint, 96));
    let cleared = [WetTransparency::Fill, WetTransparency::Keep, WetTransparency::Smear].map(|t| alpha(t, &into_clear, 72));
    assert!(painted[0] > 0.99 && painted[1] > 0.99 && painted[2] < 0.7, "dragging clear into paint thins it only with Smear: {painted:?}");
    assert!(cleared[0] > 0.3 && cleared[1] < 0.01 && cleared[2] > 0.3, "dragging paint into clear fills it unless Keep: {cleared:?}");
}

#[test]
fn one_color_paints_the_same_whatever_the_brush_keeps_for_separate_colors() {
    use layer_core::{BrushWetMix, WetTransparency};
    type Edit = fn(&mut layer_core::BrushSnapshot);
    let cases: [(&str, Edit); 3] = [
        ("second tip", |brush| brush.second_brush = Some(layer_core::BrushSecond { join: layer_core::SecondBrushJoin::Multiply, ..Default::default() })),
        ("multiply", |brush| brush.rendering.blend_mode = BrushBlendMode::Multiply),
        ("wet edge", |brush| {
            brush.rendering.wet_edge = 1.0;
            brush.stabilization.filter = layer_core::InputFilter::Ordered;
        }),
    ];
    let clear = make_dab([64.0, 32.0], 64.0, [0.0, 0.0, 0.0, 1.0], 0.0, 1.0);
    let ground = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut different = Vec::new();
    for (label, edit) in cases {
        let mut paint = |kept: BrushWetMix| {
            let mut brush = wet_test_brush(Default::default(), BrushAccumulation::Flow);
            brush.wet_mix = BrushWetMix { charge: 0.5, dilution: 0.2, pull: 0.5, mix_as_one: true, ..kept };
            edit(&mut brush);
            let mut dabs: Vec<Dab> = wet_drag(40..92, 0.5, 0.5).into_iter()
                .map(|dab| Dab { dilution: 0.2, color_rgba_linear: [0.1, 0.2, 0.6, 1.0], ..dab }).collect();
            if brush.second_brush.is_some() { dabs.push(second_hit(64.0, 32.0, 40.0)); }
            wet_stamp_with(&mut r, ground.clone(), clear, DabStyle::for_brush(&brush, StrokeTool::Brush), &dabs)
        };
        let plain = paint(BrushWetMix::default());
        let middle = plain[32 * 128 + 64];
        assert!(middle[3] > 0.3, "{label} paints a clear layer: {middle:?}");
        for transparency in [WetTransparency::Keep, WetTransparency::Smear] {
            let kept = paint(BrushWetMix { transparency, blur: 0.5, average: 0.5, over_paint: 0.5, ..Default::default() });
            if kept != plain { different.push((label, transparency, kept[32 * 128 + 64], middle)); }
        }
    }
    assert!(different.is_empty(), "{different:?}");
}

fn wet_drag(xs: std::ops::Range<u32>, pull: f32, deposit: f32) -> Vec<Dab> {
    xs.step_by(6).enumerate().map(|(i, x)| wet_test_dab(x as f32, i as f32 * 0.25, pull, deposit)).collect()
}

fn wet_transparency_brush(transparency: layer_core::WetTransparency, pull: f32) -> layer_core::BrushSnapshot {
    wet_test_brush(layer_core::BrushWetMix { dilution: 0.0, pull, attack: 1.0, charge: 1.0, transparency, ..Default::default() }, BrushAccumulation::Flow)
}

#[test]
fn keep_and_a_colourless_smear_lay_no_wet_edge_rim_on_a_clear_layer() {
    use layer_core::WetTransparency;
    let clear = make_dab([64.0, 32.0], 64.0, [0.0, 0.0, 0.0, 1.0], 0.0, 1.0);
    for (transparency, deposit) in [(WetTransparency::Keep, 1.0), (WetTransparency::Smear, 0.0)] {
        let mut style = DabStyle::for_brush(&wet_transparency_brush(transparency, 0.9), StrokeTool::Brush);
        style.rendering.wet_edge = 1.0;
        let most = wet_stamp_over_base(clear, style, &wet_drag(40..92, 0.9, deposit)).iter().map(|p| p[3]).fold(0.0, f32::max);
        assert!(most < 0.002, "{transparency:?} leaves a clear layer clear: {most}");
    }
}

#[test]
fn a_smear_thins_paint_the_same_in_any_blend_mode() {
    let paint = Dab { radii: [40.0, 40.0], ..make_dab([128.0, 32.0], 40.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0) };
    let alpha = |blend_mode| {
        let mut brush = wet_transparency_brush(layer_core::WetTransparency::Smear, 0.9);
        brush.rendering.blend_mode = blend_mode;
        wet_stamp_over_base(paint, DabStyle::for_brush(&brush, StrokeTool::Brush), &wet_drag(40..92, 0.9, 0.0))[32 * 128 + 96][3]
    };
    let (normal, multiply) = (alpha(BrushBlendMode::Normal), alpha(BrushBlendMode::Multiply));
    assert!(normal < 0.7 && (normal - multiply).abs() < 0.01, "Multiply smears like Normal: {multiply} against {normal}");
}

#[test]
fn an_alpha_locked_smear_of_clear_paint_keeps_the_layer_colour() {
    let red = Dab { radii: [40.0, 40.0], ..make_dab([128.0, 32.0], 40.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0) };
    let mut style = DabStyle::for_brush(&wet_transparency_brush(layer_core::WetTransparency::Smear, 1.0), StrokeTool::Brush);
    style.alpha_locked = true;
    let p = wet_stamp_over_base(red, style, &wet_drag(40..92, 1.0, 0.0))[32 * 128 + 96];
    assert!(p[3] > 0.99 && p[0] > 0.9 && p[1] < 0.05, "a locked layer keeps its red: {p:?}");
}

#[test]
fn a_wet_blender_inside_a_selection_picks_up_no_paint_from_outside_it() {
    use layer_core::BrushWetMix;
    let paint = Dab { radii: [44.0, 44.0], ..make_dab([20.0, 32.0], 44.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0) };
    let brush = wet_test_brush(BrushWetMix { dilution: 0.0, pull: 0.9, attack: 1.0, charge: 1.0, ..Default::default() }, BrushAccumulation::Flow);
    let dabs: Vec<Dab> = (0..9).map(|i| wet_test_dab(64.0 + 6.0 * i as f32, i as f32 * 0.25, 0.9, 0.0)).collect();
    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let unselected = wet_stamp_over_base(paint, style.clone(), &dabs)[32 * 128 + 100][3];
    let right = [[64.0, 0.0], [128.0, 0.0], [128.0, 64.0], [64.0, 64.0]].map(|[x, y]| Point { x, y });
    style.selection = Some(Arc::new(Selection::polygon(right.to_vec()).unwrap()));
    let selected = wet_stamp_over_base(paint, style, &dabs)[32 * 128 + 100][3];
    assert!(unselected > 0.3, "without a selection the blender carries the paint it starts on: {unselected}");
    assert!(selected < 0.01, "paint outside the selection must stay out of the blender: {selected}");
}

#[test]
fn a_blurred_wet_blender_picks_up_no_paint_its_round_tip_does_not_touch() {
    use layer_core::BrushWetMix;
    let beside = Dab { radii: [12.0, 12.0], ..make_dab([92.0, 60.0], 12.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0) };
    let mut brush = wet_test_brush(BrushWetMix { dilution: 0.0, pull: 0.9, attack: 1.0, charge: 1.0, ..Default::default() }, BrushAccumulation::Flow);
    brush.wet_mix.blur = 1.0;
    let px = wet_stamp_over_base(beside, DabStyle::for_brush(&brush, StrokeTool::Brush), &[wet_test_dab(64.0, 0.0, 0.9, 0.0)]);
    let inside = px[47 * 128 + 79][3];
    assert!(inside < 0.002, "paint beyond the round tip must not blur into the dab: {inside}");
}

#[test]
fn a_soft_colourless_smear_leaves_an_even_opaque_layer_opaque() {
    let base = make_dab([64.0, 32.0], 200.0, [0.2, 0.4, 0.6, 1.0], 1.0, 1.0);
    let mut brush = wet_transparency_brush(layer_core::WetTransparency::Smear, 0.9);
    brush.tip = BrushTip::AnalyticEllipse;
    let dabs: Vec<Dab> = wet_drag(40..90, 0.9, 0.0).into_iter().map(|dab| Dab { hardness: 0.2, ..dab }).collect();
    let least = wet_stamp_over_base(base, DabStyle::for_brush(&brush, StrokeTool::Brush), &dabs).iter().map(|p| p[3]).fold(1.0, f32::min);
    assert!(least > 0.99, "smearing an even layer with itself keeps it opaque: {least}");
}

#[test]
fn a_hard_wet_tip_picks_up_nothing_from_just_outside_it() {
    let mut base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    base_style.rendering.anti_aliasing = false;
    let stripe = Dab { radii: [0.5, 40.0], ..make_dab([40.5, 32.0], 0.5, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0) };
    let mut brush = wet_transparency_brush(layer_core::WetTransparency::Fill, 0.9);
    brush.tip = BrushTip::AnalyticEllipse;
    brush.rendering.anti_aliasing = false;
    let tap = Dab { center: Point { x: 32.25, y: 32.5 }, radii: [8.0, 8.0], ..wet_test_dab(32.0, 0.0, 0.9, 0.0) };
    let px = wet_stamp_over_layer(base_style, stripe, DabStyle::for_brush(&brush, StrokeTool::Brush), &[tap]);
    assert!(px[32 * 128 + 40][3] > 0.99, "the stripe is painted: {:?}", px[32 * 128 + 40]);
    let inside = (24..40).map(|x| px[32 * 128 + x][3]).fold(0.0, f32::max);
    assert!(inside < 0.002, "the tip lays none of the stripe it does not touch: {inside}");
}

#[test]
fn a_tiny_image_wet_tip_picks_up_from_the_footprint_it_paints() {
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.wet_mix = layer_core::BrushWetMix { pull: 0.5, ..Default::default() };
    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    style.tip = BrushTip::Mask(AssetId::from("test:tiny-wet-tip"));
    style.rendering.anti_aliasing = true;
    let mut dab = make_dab([32.25, 32.5], 1.0, [0.0, 0.0, 1.0, 1.0], 1.0, 1.0);
    dab.material = [0.0, 0.5, 1.0, 0.0];
    let expanded = layer_render::stamp_expand_wet_dabs(&style, &[dab], &mut None);
    let binned = bin_dabs(&style, &expanded, [64, 64], TipMetrics { side: 64, coverage: &[1.0], ..Default::default() }, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None);
    let (pickup, _, _) = prepare_wet_microbatch(&style, RgbSpace::Srgb, &expanded, [64, 64], &mut WetCursor::default(), &binned, usize::MAX, |_| Some(SlotRef { block: 0, slot: 0 }), |_| SlotRef { block: 0, slot: 0 }).unwrap();
    let [_, _, rx, ry] = pickup[0].dabs[0].center_radii;
    let [_, _, ax, _] = binned.dabs[0].c_ax;
    let ay = f32::from_bits(binned.dabs[0].ay_packed[1]);
    assert!((rx * ax - 1.0).abs() < 1e-5 && (ry * ay - 1.0).abs() < 1e-5, "pickup radii {rx}, {ry} must invert the deposit axes {ax}, {ay}");
}

#[test]
fn a_wet_stamp_drops_what_it_picked_up_when_the_pen_turns_as_it_lands() {
    let mut brush = wet_test_brush(
        layer_core::BrushWetMix { dilution: 0.0, pull: 0.9, attack: 0.3, charge: 0.5, ..Default::default() },
        BrushAccumulation::Flow,
    );
    brush.diameter = 32.0;
    brush.aspect = 0.25;
    brush.spacing = 0.25;
    brush.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
    brush.shape.follow_direction = 1.0;
    brush.stabilization.strength = 0.0;
    brush.mappings = std::sync::Arc::from([]);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let blue = make_dab([24.0, 14.0], 8.0, [0.0, 0.0, 1.0, 1.0], 1.0, 1.0);
    let generate = |wobble: &[[f32; 2]]| {
        let points: Vec<_> = wobble
            .iter()
            .copied()
            .chain((1..=12).map(|k| [24.0 + 6.0 * k as f32, 32.0]))
            .enumerate()
            .map(|(i, [x, y])| layer_core::StrokePoint {
                position: Point { x, y },
                pressure: 0.9,
                tilt: [0.0, 0.0],
                twist: 0.0,
                elapsed_micros: i as u32 * 4_000,
            })
            .collect();
        let stroke = layer_core::Stroke::new(
            StrokeId(41),
            layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
            StrokeTool::Brush,
            brush.clone(),
            points,
        )
        .unwrap();
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        dabs
    };
    let steady_dabs = generate(&[[24.0, 32.0]]);
    let wobbled_dabs = generate(&[[24.0, 32.0], [24.0, 33.0], [24.0, 34.0]]);
    let mut crossed_dabs = steady_dabs.clone();
    crossed_dabs[0].rotation = [0.0, 1.0];
    crossed_dabs[0].motion = [0.0, 1.0];
    let laid = |dabs: &[Dab]| wet_stamp_over_base(blue, style.clone(), dabs)[32 * 128 + 60];
    let (steady, carried, wobbled) = (laid(&steady_dabs), laid(&crossed_dabs), laid(&wobbled_dabs));
    let apart = |a: [f32; 4], b: [f32; 4]| (0..4).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max);
    assert!(apart(carried, steady) > 0.1, "a crosswise landing carries blue over: {carried:?} beside {steady:?}");
    assert!(apart(wobbled, steady) < 2e-3, "a wobbled landing never turns crosswise: {wobbled:?} beside {steady:?}");
}

#[test]
fn a_turned_landing_lays_every_step_along_the_stroke() {
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 32.0;
    brush.aspect = 0.25;
    brush.spacing = 0.2;
    brush.shape.follow_direction = 1.0;
    brush.stabilization.strength = 0.0;
    brush.mappings = std::sync::Arc::from([]);
    brush.wet_mix.pull = 0.5;
    brush.grain = Some(layer_core::BrushGrain {
        texture: Some("test:grain".into()),
        placement: layer_core::GrainPlacement::FollowsStroke,
        ..Default::default()
    });
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let points: Vec<_> = [[32.0, 32.0], [32.0, 33.0], [32.0, 34.0], [48.0, 32.0], [64.0, 32.0]]
        .into_iter()
        .enumerate()
        .map(|(i, [x, y])| layer_core::StrokePoint {
            position: Point { x, y },
            pressure: 0.9,
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: i as u32 * 4_000,
        })
        .collect();
    let stroke = layer_core::Stroke::new(
        StrokeId(42),
        layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::from_index(1)),
        StrokeTool::Brush,
        brush,
        points,
    )
    .unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let steps = layer_render::stamp_expand_wet_dabs(&style, &dabs, &mut None);
    assert!(steps.len() > dabs.len(), "the gap is filled: {} vs {}", steps.len(), dabs.len());
    assert!(steps.iter().all(|dab| (dab.rotation[0] - 1.0).abs() < 1e-3 && dab.rotation[1].abs() < 1e-3 && dab.previous_contact[2].abs() < 1e-3));
}

#[test]
fn a_paint_mixing_wet_load_of_blue_topped_up_with_yellow_turns_green() {
    use layer_core::{BrushWetMix, ColorMixSpace};
    let [blue, yellow] = [[0x00, 0x21, 0x85], [0xfc, 0xd2, 0x00]].map(|code: [u8; 3]| {
        let [r, g, b] = code.map(|c| RgbSpace::Srgb.decode(f64::from(c) / 255.) as f32);
        [r, g, b, 1.0]
    });
    for mix_space in [ColorMixSpace::Paint, ColorMixSpace::LinearRgb] {
        let wet_mix = BrushWetMix { dilution: 0.0, pull: 1.0, attack: 1.0, charge: 1.0, mix_space, ..Default::default() };
        let mut brush = wet_test_brush(wet_mix, BrushAccumulation::Flow);
        brush.color_rgba_linear = yellow;
        let base = make_dab([64.0, 32.0], 64.0, blue, 0.5, 1.0);
        let dab = Dab { color_rgba_linear: yellow, ..wet_test_dab(64.0, 0.0, 1.0, 1.0) };
        let p = wet_stamp_over_base(base, DabStyle::for_brush(&brush, StrokeTool::Brush), &[dab])[32 * 128 + 64];
        let green = p[1] > 1.5 * p[0] && p[1] > 1.5 * p[2];
        assert_eq!(green, mix_space == ColorMixSpace::Paint, "{mix_space:?}: blue held paint topped up with yellow gives {p:?}");
    }
}

#[test]
fn a_wet_load_keeps_the_opacity_it_picks_up_and_tops_up_to_its_least_opacity() {
    use layer_core::{BrushWetMix, ColorMixSpace};
    let cases = [(ColorMixSpace::LinearRgb, 1.0, 1.0, [0.529, 1.0]), (ColorMixSpace::Classic, 1.0, 1.0, [0.423, 1.0]), (ColorMixSpace::LinearRgb, 0.5, 0.7, [0.168, 0.61])];
    for (mix_space, charge, pull, [color, alpha]) in cases {
        let wet_mix = BrushWetMix { dilution: 0.0, pull, attack: 1.0, charge, mix_space, ..Default::default() };
        let brush = wet_test_brush(wet_mix, BrushAccumulation::Flow);
        let p = wet_stamp_over(0.5, &brush, &[wet_test_dab(64.0, 0.0, pull, charge)])[32 * 128 + 64];
        assert!(
            (p[3] - alpha).abs() < 0.005 && p.iter().take(3).all(|c| (c - color).abs() < 0.008),
            "{mix_space:?} charge {charge} pull {pull} over half-opaque black must lay {color} at opacity {alpha}, got {p:?}"
        );
    }
}

#[test]
fn a_two_colour_wet_load_lays_its_second_colour_where_the_tip_image_says_and_turns_with_the_tip() {
    use layer_core::{BrushWetMix, ColorMixSpace, TipSecondColor};
    let paint = |enabled: bool, rotation: [f32; 2]| {
        let extent = [128u32, 64u32];
        let doc = paint_document(extent, "two-colour-load");
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let id = AssetId::from("test:two-colour-halves");
        let bytes: Vec<u8> = (0..32 * 32).map(|i| if i % 32 < 16 { 255 } else { 0 }).collect();
        r.prepare_asset(&id, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &bytes }).unwrap();
        let wet_mix = BrushWetMix { dilution: 0.0, pull: 1.0, attack: 1.0, charge: 1.0, mix_space: ColorMixSpace::LinearRgb, ..Default::default() };
        let mut brush = wet_test_brush(wet_mix, BrushAccumulation::Flow);
        brush.second_color = enabled.then_some(TipSecondColor { strength: 1.0, tip: BrushTip::Mask(id) });
        brush.color_dynamics.secondary_color_rgba_linear = [0.0, 0.0, 1.0, 1.0];
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let mut dab = make_dab([64.0, 32.0], 24.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
        (dab.rotation, dab.motion) = (rotation, rotation);
        dab.contact = [1.0, 0.0, 0.0, 1.0];
        dab.material = [0.0, 1.0, 1.0, 0.0];
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[dab],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let px = canonical_pixels(&mut r);
        [52, 76].map(|x| { let p = pixel_at(&px, extent[0], x, 32); [p[0] / p[3], p[2] / p[3]] })
    };
    let [left, right] = paint(true, [1.0, 0.0]);
    assert!(left[1] > 0.9 && left[0] < 0.1 && right[0] > 0.9 && right[1] < 0.1, "second colour on the image's side only: {left:?} {right:?}");
    let [left, right] = paint(true, [-1.0, 0.0]);
    assert!(right[1] > 0.9 && left[0] > 0.9, "the load turns with the tip: {left:?} {right:?}");
    let [left, right] = paint(false, [1.0, 0.0]);
    assert!(left[0] > 0.9 && right[0] > 0.9 && left[1] < 0.1, "without a second tip the load is one colour: {left:?} {right:?}");
}

#[test]
fn a_two_colour_load_from_fine_stripes_lays_an_even_mix_at_reservoir_scale() {
    use layer_core::{BrushWetMix, ColorMixSpace, TipSecondColor};
    let extent = [512u32, 320u32];
    let doc = paint_document(extent, "two-colour-stripes");
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let id = AssetId::from("test:two-colour-stripes");
    let bytes: Vec<u8> = (0..256 * 256).map(|i| if matches!(i % 4, 1 | 2) { 255 } else { 0 }).collect();
    r.prepare_asset(&id, HostImage { width: 256, height: 256, stride: 256, format: PixelFormat::R8Unorm, bytes: &bytes }).unwrap();
    let wet_mix = BrushWetMix { dilution: 0.0, pull: 1.0, attack: 1.0, charge: 1.0, mix_space: ColorMixSpace::LinearRgb, ..Default::default() };
    let mut brush = wet_test_brush(wet_mix, BrushAccumulation::Flow);
    brush.second_color = Some(TipSecondColor { strength: 1.0, tip: BrushTip::Mask(id) });
    brush.color_dynamics.secondary_color_rgba_linear = [0.0, 0.0, 1.0, 1.0];
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut dab = make_dab([256.0, 160.0], 128.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    dab.material = [0.0, 1.0, 1.0, 0.0];
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    for x in (200..312).step_by(3) {
        let p = pixel_at(&px, extent[0], x, 160);
        let [red, blue] = [p[0] / p[3], p[2] / p[3]];
        assert!((0.3..0.7).contains(&red) && (0.3..0.7).contains(&blue), "x {x}: stripes finer than the load must mix evenly, got red {red} blue {blue}");
    }
}

fn used_wet_deposits(reqs: &super::StampPacketRequirements) -> Vec<usize> {
    (0..super::WET_DEPOSIT_COUNT).filter(|&variant| reqs.wet[variant]).collect()
}

#[test]
fn a_packet_ending_one_wet_stroke_and_starting_a_two_colour_one_needs_both_wet_pipelines() {
    use layer_core::{BrushWetMix, TipSecondColor};
    let extent = [128u32, 64u32];
    let doc = paint_document(extent, "two-wet-strokes");
    let tid = target(&doc);
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut brush = wet_test_brush(BrushWetMix { pull: 1.0, ..Default::default() }, BrushAccumulation::Flow);
    let plain = DabStyle::for_brush(&brush, StrokeTool::Brush);
    brush.second_color = Some(TipSecondColor { strength: 1.0, tip: BrushTip::Mask(AssetId::from("test:two-colour")) });
    let two = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let dabs = [wet_test_dab(40.0, 0.0, 1.0, 1.0), wet_test_dab(80.0, 0.0, 1.0, 1.0)];
    let batches = [
        make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 1, plain, extent),
        make_batch(tid, 2, DabBatchKind::Persistent, true, false, 1, 1, two, extent),
    ];
    let reqs = r.stamp.packet_requirements(&r.device, &FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }, RgbSpace::Srgb, SampleDepth::U8, false, |s, m| r.dispatched_accum_variants(s, m));
    assert_eq!(used_wet_deposits(&reqs), [0, 2], "both the one-colour and the two-colour wet pipelines are required");
}

#[test]
fn a_pigment_wet_stroke_needs_its_own_wet_pipelines() {
    use layer_core::{BrushWetMix, ColorMixSpace};
    let extent = [128u32, 64u32];
    let doc = paint_document(extent, "pigment-wet-strokes");
    let tid = target(&doc);
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let style = |mix_space| DabStyle::for_brush(&wet_test_brush(BrushWetMix { pull: 1.0, mix_space, ..Default::default() }, BrushAccumulation::Flow), StrokeTool::Brush);
    let mut textured = wet_test_brush(BrushWetMix { pull: 1.0, mix_space: ColorMixSpace::Paint, ..Default::default() }, BrushAccumulation::Flow);
    textured.grain = Some(layer_core::BrushGrain { depth: 0.5, ..Default::default() });
    let textured_style = DabStyle::for_brush(&textured, StrokeTool::Brush);
    let dabs = [wet_test_dab(40.0, 0.0, 1.0, 1.0), wet_test_dab(80.0, 0.0, 1.0, 1.0), wet_test_dab(100.0, 0.0, 1.0, 1.0)];
    let batches = [
        make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 1, style(ColorMixSpace::Oklab), extent),
        make_batch(tid, 2, DabBatchKind::Persistent, true, false, 1, 1, style(ColorMixSpace::Paint), extent),
        make_batch(tid, 3, DabBatchKind::Persistent, true, false, 2, 1, textured_style.clone(), extent),
    ];
    let reqs = r.stamp.packet_requirements(&r.device, &FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }, RgbSpace::Srgb, SampleDepth::U8, false, |s, m| r.dispatched_accum_variants(s, m));
    assert_eq!(used_wet_deposits(&reqs), [0, 4, super::WET_DEPOSIT_PLAIN_PAINT], "Oklab, textured pigment, and plain pigment wet strokes use separate wet pipelines");
    let plain_paint = style(ColorMixSpace::Paint);
    assert_eq!(super::wet_deposit_variant(false, &plain_paint, Some(0)), super::WET_DEPOSIT_PLAIN_PAINT);
    assert_eq!(super::wet_deposit_variant(false, &plain_paint, Some(super::binning::FLAG_HAS_GRAIN)), 4);
    assert_eq!(super::wet_deposit_variant(false, &plain_paint, Some(super::binning::FLAG_FRACTIONAL_CEILING)), 4);
    assert_eq!(super::wet_deposit_variant(true, &plain_paint, Some(0)), 5);
    assert_eq!(super::wet_deposit_variant(false, &textured_style, Some(0)), 4);
}

#[test]
fn only_a_mirrored_wet_stroke_runs_the_deposit_that_compares_copies() {
    for preset in DefaultBrushPreset::ALL {
        let mut style = DabStyle::for_brush(&default_brush(preset), StrokeTool::Brush);
        if !style.stamp_wet_mix() { continue; }
        for is_f32 in [false, true] {
            style.symmetry = None;
            let alone = super::wet_variant(is_f32, &style);
            assert!(super::wet_grained_deposit(alone) < super::WET_DEPOSIT_COPIES, "{preset:?}");
            style.symmetry = Some(layer_render::DabSymmetry { guide: layer_core::Symmetry { center: layer_core::Point { x: 64.0, y: 32.0 }, axis: layer_core::Point { x: 0.0, y: 1.0 }, mode: layer_core::SymmetryMode::Mirror, sections: 2 }, placed: true });
            let mirrored = super::wet_variant(is_f32, &style);
            assert_eq!(super::wet_grained_deposit(mirrored), super::wet_grained_deposit(alone) + super::WET_DEPOSIT_COPIES, "{preset:?}");
            assert_eq!(super::wet_base_from_deposit(mirrored), super::wet_base_from_deposit(alone), "{preset:?}");
        }
    }
}

#[test]
fn plain_paint_wet_deposit_matches_generic_bitwise() {
    let extent = [256u32, 128];
    let color_u8 = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color_u8).unwrap();
    let doc = doc_with_color(extent, color_u8);
    let tid = target(&doc);
    let paper = doc.paper_binding(tid);
    r.prepare_paper_binding(&paper, crate::startup::BRUSH).unwrap();
    let mut plain_brush = default_brush(DefaultBrushPreset::HogFlat);
    plain_brush.grain = None;
    let mut zero_grain_brush = plain_brush.clone();
    zero_grain_brush.grain = Some(layer_core::BrushGrain { depth: 0.0, ..Default::default() });
    let plain_style = DabStyle::for_brush(&plain_brush, StrokeTool::Brush);
    let mut generic_style = DabStyle::for_brush(&zero_grain_brush, StrokeTool::Brush);
    generic_style.paper = Some(paper);
    assert_eq!(super::wet_variant(false, &plain_style), super::WET_DEPOSIT_PLAIN_PAINT);
    assert_eq!(super::wet_variant(false, &generic_style), 4);
    let stroke = layer_core::Stroke::new(
        StrokeId(901),
        tid,
        StrokeTool::Brush,
        plain_brush,
        Arc::from([
            layer_core::StrokePoint { position: Point { x: 40.0, y: 64.0 }, pressure: 0.85, tilt: [0.2, 0.0], twist: 0.0, elapsed_micros: 0 },
            layer_core::StrokePoint { position: Point { x: 216.0, y: 64.0 }, pressure: 0.65, tilt: [0.2, 0.0], twist: 0.0, elapsed_micros: 24_000 },
        ]),
    ).unwrap();
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let base_dab = make_dab([96.0, 64.0], 56.0, [0.9, 0.75, 0.1, 1.0], 1.0, 1.0);
    let base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let empty = doc.target_raster(tid).unwrap().clone();
    let setup_ground = |r: &mut WgpuRasterizer| {
        submit_settled(r, FramePacket { restore_rasters: &[(tid, empty.clone())], ..packet(doc.scene(), extent) });
        submit_settled(r, FramePacket {
            dabs: &[base_dab],
            dab_batches: &[make_batch(tid, 900, DabBatchKind::Persistent, true, true, 0, 1, base_style.clone(), extent)],
            ..packet(doc.scene(), extent)
        });
    };
    setup_ground(&mut r);
    let px_ground = canonical_pixels(&mut r);
    let run = |r: &mut WgpuRasterizer, style: DabStyle| {
        setup_ground(r);
        submit_settled(r, FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 901, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
            ..packet(doc.scene(), extent)
        });
        canonical_pixels(r)
    };
    let px_plain = run(&mut r, plain_style);
    let px_generic = run(&mut r, generic_style);
    let changed = px_plain.iter().zip(&px_ground).filter(|(a, b)| a != b).count();
    assert!(changed > 256, "Oil Paint must change pixels from the ground (changed={changed})");
    assert_eq!(px_plain, px_generic, "plain paint wet deposit must match generic deposit bitwise");
}

#[test]
fn a_wet_dab_that_moves_no_paint_leaves_its_coverage_for_the_next() {
    use layer_core::BrushWetMix;
    for (dilution, pull, first) in [(0.8, 0.0, 0.00002), (0.0, 0.1, 0.000009)] {
        let wet_mix = BrushWetMix { dilution, pull, attack: 1.0, charge: 1.0, ..Default::default() };
        let brush = wet_test_brush(wet_mix, BrushAccumulation::Max);
        let dabs = [wet_test_dab(52.0, 0.0, pull, first), wet_test_dab(61.6, 0.4, pull, 1.0)].map(|dab| Dab { dilution, ..dab });
        let p = wet_stamp_over(0.0, &brush, &dabs)[32 * 128 + 56];
        assert!(p[3] > 0.15, "dilution {dilution}: a loaded dab must paint where a nearly empty one passed first, got {p:?}");
    }
}

#[test]
fn a_wet_exchange_counts_the_travel_under_dabs_that_lay_no_paint() {
    use layer_core::BrushWetMix;
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.wet_mix = BrushWetMix { pull: 0.5, dilution: 0.3, ..Default::default() };
    brush.spacing = 0.4;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let at = |distance: f32, flow: f32| {
        let mut dab = make_dab([16.0 + distance * 16.0, 32.0], 8.0, [0.0, 0.0, 1.0, 1.0], flow, 1.0);
        dab.contact[2] = distance;
        dab.dilution = style.wet_mix.dilution;
        dab.material = [0.0, 0.5, 1.0, 0.0];
        dab
    };
    let last_exchange = |dabs: &[Dab]| {
        let expanded = layer_render::stamp_expand_wet_dabs(&style, dabs, &mut None);
        let binned = bin_dabs(&style, &expanded, [128, 64], TipMetrics { side: 64, coverage: &[1.0], ..Default::default() }, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None);
        let (pickup, _, _) = prepare_wet_microbatch(&style, RgbSpace::Srgb, &expanded, [128, 64], &mut WetCursor::default(), &binned, usize::MAX, |_| Some(SlotRef { block: 0, slot: 0 }), |_| SlotRef { block: 0, slot: 0 }).unwrap();
        pickup[0].dabs.last().unwrap().rot_fresh_kept
    };
    let skipped = last_exchange(&[at(0.0, 1.0), at(0.4, 0.0), at(0.8, 1.0)]);
    let direct = last_exchange(&[at(0.0, 1.0), at(0.8, 1.0)]);
    assert_eq!(skipped, direct, "a dab that lays no paint must not swallow the travel before it");
}

#[test]
fn a_wet_stamp_breaks_up_where_stroke_distance_deepens_its_paper() {
    use layer_core::BrushWetMix;
    let extent = [192u32, 64u32];
    let doc = paint_document(extent, "wet-dry-brush");
    let tid = target(&doc);
    let paper_id = AssetId::from("test:wet-dry-paper");
    let paper: Vec<u8> = (0..32u32).flat_map(|y| (0..32u32).map(move |x| if (x / 4 + y / 4) % 2 == 0 { 255 } else { 0 })).collect();
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.prepare_asset(&paper_id, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &paper }).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 24.0;
    brush.opacity = 1.0;
    brush.hardness = 0.9;
    brush.spacing = 0.1;
    brush.grain = Some(BrushGrain { texture: Some(paper_id.clone()), mode: GrainBlendMode::Subtract, ..BrushGrain::paper(1.0) });
    brush.mappings = Arc::from([layer_core::BrushMapping {
        sensor: layer_core::BrushSensor::StrokeDistance,
        target: layer_core::BrushTarget::GrainDepth,
        combine: layer_core::BrushCombine::Replace,
        input_min: 0.0,
        input_max: 120.0,
        output_scale: 1.0,
        output_bias: 0.0,
        curve: layer_core::BrushCurve::LINEAR, rule: None,
    }]);
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.color_rgba_linear = [0.8, 0.1, 0.1, 1.0];
    brush.wet_mix = BrushWetMix { charge_depletion: 0.02, ..Default::default() };
    let dabs = wet_stroke_dabs(&brush, tid, 12.0, 180.0, 32.0);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let pixels = canonical_pixels(&mut r);
    let gaps = |x0: usize, x1: usize| {
        let alphas: Vec<f32> = (26..38).flat_map(|y| (x0..x1).map(move |x| (y, x))).map(|(y, x)| pixels[y * extent[0] as usize + x][3]).collect();
        alphas.iter().filter(|&&a| a < 0.05).count() as f32 / alphas.len() as f32
    };
    let (fresh, dry) = (gaps(24, 48), gaps(150, 174));
    assert!(fresh < 0.05, "a fresh stroke covers its core: gaps={fresh}");
    assert!(dry > 0.3, "deep paper must break the dry end of the stroke: gaps={dry}");
}

#[test]
fn a_dense_wet_stamp_shows_each_opening_dab_as_it_lands() {
    use layer_core::BrushWetMix;
    let extent = [96u32, 64u32];
    let doc = paint_document(extent, "wet-opening");
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 24.0;
    brush.opacity = 1.0;
    brush.spacing = 0.05;
    brush.grain = None;
    brush.mappings = Arc::from([]);
    brush.color_rgba_linear = [0.8, 0.1, 0.1, 1.0];
    brush.wet_mix = BrushWetMix { dilution: 0.3, ..Default::default() };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    assert!(style.stamp_wet_mix() && style.wet_microbatch_k() > 1);
    let template = wet_stroke_dabs(&brush, tid, 16.0, 18.0, 32.0)[0];
    for (i, x) in [16.0f32, 48.0, 80.0].into_iter().enumerate() {
        let dab = Dab { center: Point { x, y: 32.0 }, contact: [template.contact[0], template.contact[1], x - 16.0, template.contact[3]], ..template };
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: i == 0,
                dabs: &[dab],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, i == 0, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let pressed = canonical_pixels(&mut r)[32 * extent[0] as usize + x as usize][3];
        assert!(pressed > 0.5, "dab {i} must land while the pen rests: alpha={pressed}");
    }
}

#[test]
fn wet_stamp_golden_models_and_strip_matches_canvas() {
    use layer_core::{BrushWetMix, ColorMixSpace, DefaultBrushPreset, color::{RgbSpace, oklab}};
    let extent = [128u32, 64u32];
    let doc = paint_document(extent, "wet-golden");
    let tid = target(&doc);

    for mix in ColorMixSpace::ALL {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut base = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
        base.diameter = 128.0;
        base.opacity = 1.0;
        base.hardness = 1.0;
        base.grain = None;
        base.rendering.accumulation = layer_core::BrushAccumulation::Flow;
        base.color_rgba_linear = [0.0, 0.0, 1.0, 1.0];
        let mut base_dab = make_dab([64.0, 32.0], 64.0, [0.0, 0.0, 1.0, 1.0], 1.0, 1.0);
        base_dab.contact = [1.0, 0.0, 0.0, 1.0];
        let base_style = DabStyle::for_brush(&base, StrokeTool::Brush);
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs: &[base_dab],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, base_style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let mut brush = base.clone();
        brush.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
        brush.wet_mix = BrushWetMix { dilution: 0.5, pull: 0.0, mix_space: mix, ..Default::default() };
        let mut dab = make_dab([64.0, 32.0], 32.0, [1.0, 1.0, 0.0, 1.0], 1.0, 1.0);
        dab.contact = [1.0, 0.0, 0.0, 1.0];
        dab.dilution = brush.wet_mix.dilution;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        submit_settled(
            &mut r,
            FramePacket {
                dabs: &[dab],
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let raw = canonical_pixels(&mut r)[32 * extent[0] as usize + 64];
        let actual = [0, 1, 2].map(|c| {
            let v = if raw[3] > 1e-5 { raw[c] / raw[3] } else { 0.0 };
            (RgbSpace::Srgb.encode(f64::from(v)).clamp(0.0, 1.0) * 255.0).round() as u8
        });
        let expected_lin = match mix {
            ColorMixSpace::LinearRgb => [0.5, 0.5, 0.5],
            ColorMixSpace::Oklab => {
                let a = oklab::to_lab([0.0, 0.0, 1.0]);
                let b = oklab::to_lab([1.0, 1.0, 0.0]);
                oklab::from_lab(std::array::from_fn(|i| 0.5 * (a[i] + b[i])))
            }
            ColorMixSpace::Classic => [0.5, 0.5, 0.5].map(|v| RgbSpace::Srgb.decode(v)),
            ColorMixSpace::Paint => layer_core::color::paint_mix::mix_linear(RgbSpace::Srgb, [0.0, 0.0, 1.0], [1.0, 1.0, 0.0], 0.5),
        };
        let expected = expected_lin.map(|v| (RgbSpace::Srgb.encode(v).clamp(0.0, 1.0) * 255.0).round() as u8);
        for c in 0..3 {
            assert!(actual[c].abs_diff(expected[c]) <= 2, "{mix:?}: actual={actual:?} expected={expected:?}");
        }
    }

    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 24.0;
    brush.opacity = 1.0;
    brush.hardness = 0.85;
    brush.spacing = 0.15;
    brush.grain = None;
    brush.rendering.accumulation = layer_core::BrushAccumulation::Flow;
    brush.color_rgba_linear = [0.8, 0.1, 0.1, 1.0];
    brush.wet_mix = BrushWetMix { dilution: 0.45, charge: 0.85, charge_depletion: 0.8, attack: 0.8, pull: 0.3, ..Default::default() };
    let pts: Vec<layer_core::StrokePoint> = (0..=16)
        .map(|i| layer_core::StrokePoint {
            position: Point { x: 20.0 + i as f32 * 5.5, y: 32.0 },
            pressure: 0.5 + 0.5 * (i as f32 / 16.0),
            tilt: [0.0, 0.0],
            twist: 0.0,
            elapsed_micros: i as u32 * 8_000,
        })
        .collect();
    let mut stroke = layer_core::Stroke::new(StrokeId(10), tid, StrokeTool::Brush, brush.clone(), pts).unwrap();
    stroke.pen_up = true;
    let mut dabs = Vec::new();
    layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let canvas_dabs = layer_render::stamp_expand_wet_dabs(&style, &dabs, &mut None);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &canvas_dabs,
            dab_batches: &[make_batch(tid, 10, DabBatchKind::Persistent, true, true, 0, canvas_dabs.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let canvas_px = canonical_pixels(&mut r);
    let req = BrushStampRequest {
        style,
        dabs,
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
        shape_strength: None,
        size: [128, 64],
        colored_ground: None,
        pad: false,
    };
    while !r.request_brush_stamp(11, &req).unwrap() {
        r.advance_papers(true, None).unwrap();
    }
    let prev = loop {
        if let Some(res) = r.take_brush_stamp() { break res.unwrap(); }
        r.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).ok();
    };
    let mut sq = 0.0_f64;
    let mut n = 0usize;
    for (c, &p) in canvas_px.iter().zip(&prev.bytes) {
        let ca = (c[3].clamp(0.0, 1.0) * 255.0).round();
        if ca > 20.0 || p > 20 {
            let d = f64::from(ca) - f64::from(p);
            sq += d * d;
            n += 1;
        }
    }
    let rms_u8 = (sq / n.max(1) as f64).sqrt();
    assert!(rms_u8 < 4.0, "wet stamp strip drifted from canvas: rms={rms_u8:.2} u8");
}

#[test]
fn wet_stamp_defers_nonresident_base_tile_without_erasing() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::BrushWetMix;

    let extent = [256u32, 256u32];
    let mut doc = paint_document(extent, "wet-nonresident");
    let blue = rgba8_source(extent, |_, _| [0, 0, 255, 255]);
    paint_mut(&mut doc).base = Some(PaintBase::new(blue.into()));
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    crate::test_support::evict_published_pages(&mut r);
    assert!(
        r.paint_layers.iter().all(|l| l.id != tid || l.pages.is_empty()),
        "base tile must be nonresident before stroke starts"
    );

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 64.0;
    brush.opacity = 1.0;
    brush.hardness = 1.0;
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    brush.wet_mix = BrushWetMix {
        dilution: 1.0,
        charge: 0.0,
        attack: 0.0,
        pull: 0.85,
        ..Default::default()
    };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut dab = make_dab([64.0, 64.0], 32.0, [1.0, 1.0, 0.0, 1.0], 1.0, 1.0);
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    dab.dilution = brush.wet_mix.dilution;
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let center = canonical_pixels(&mut r)[64 * extent[0] as usize + 64];
    assert!(
        center[2] > 0.95 && center[3] > 0.99 && center[0] < 0.05 && center[1] < 0.05,
        "nonresident blue tile must not be erased by pickup-only wet stamp, got {center:?}"
    );
}

#[test]
fn wet_stamp_interpolated_dabs_request_evicted_intermediate_page() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::BrushWetMix;

    let extent = [512u32, 512u32];
    let mut doc = paint_document(extent, "wet-interp-evicted-page");
    let blue = rgba8_source(extent, |_, _| [0, 0, 255, 255]);
    paint_mut(&mut doc).base = Some(PaintBase::new(blue.into()));
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    crate::test_support::evict_published_pages(&mut r);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 120.0;
    brush.opacity = 1.0;
    brush.hardness = 1.0;
    brush.spacing = 0.20;
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.wet_mix = BrushWetMix {
        dilution: 1.0,
        charge: 0.0,
        attack: 0.0,
        pull: 0.85,
        ..Default::default()
    };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut d0 = make_dab([234.0, 318.0], 20.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    d0.radii = [20.0, 60.0];
    d0.contact = [1.0, 0.0, 0.0, 1.0];
    d0.dilution = brush.wet_mix.dilution;
    let mut d1 = make_dab([278.0, 194.0], 20.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    d1.radii = [20.0, 60.0];
    d1.contact = [1.0, 0.0, 1.1, 1.0];
    d1.dilution = brush.wet_mix.dilution;
    let b0 = dab_pixel_bounds(&d0, true, extent).unwrap();
    let b1 = dab_pixel_bounds(&d1, true, extent).unwrap();
    assert!(b0.2 <= 256 && b0.1 >= 256, "d0 must stay strictly inside page [0, 1]: {b0:?}");
    assert!(b1.0 >= 256 && b1.3 <= 256, "d1 must stay strictly inside page [1, 0]: {b1:?}");

    let expanded = layer_render::stamp_expand_wet_dabs(&style, &[d0, d1], &mut None);
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &expanded,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, expanded.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    for (x, y) in [(248usize, 248usize), (264usize, 264usize)] {
        let p = px[y * extent[0] as usize + x];
        assert!(
            p[2] > 0.95 && p[3] > 0.99 && p[0] < 0.05 && p[1] < 0.05,
            "interpolated dab on evicted third page at ({x},{y}) must load blue base, got {p:?}"
        );
    }

    crate::test_support::evict_published_pages(&mut r);
    let mut last = None;
    let part0 = layer_render::stamp_expand_wet_dabs(&style, &[d0], &mut last);
    let part1 = layer_render::stamp_expand_wet_dabs(&style, &[d1], &mut last);
    submit_ready(
        &mut r,
        FramePacket {
            dabs: &part0,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, part0.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r,
        FramePacket {
            dabs: &part1,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, part1.len() as u32, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px2 = canonical_pixels(&mut r);
    let p = px2[248 * extent[0] as usize + 248];
    assert!(
        p[2] > 0.95 && p[3] > 0.99,
        "multi-frame interpolated dab on evicted third page must load blue base, got {p:?}"
    );
}

#[test]
fn direct_feedback_stroke_loads_evicted_pages_before_it_paints() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;

    let extent = [768u32, 256u32];
    let mut brush = layer_core::BrushSnapshot {
        curve_evaluator: layer_core::CurveEvaluator::NaturalTable,
        options: Some(Arc::new(layer_core::BrushOptions { recursive_mixing: true, spacing_caps_size: true, ..Default::default() })),
        ..Default::default()
    };
    brush.stabilization.filter = layer_core::InputFilter::Ordered;
    brush.rendering.accumulation = BrushAccumulation::Gradual;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    assert!(style.stamp_direct_feedback(false) && !style.stamp_direct_separate());
    let dab = |x: f32| make_dab([x, 128.5], 40.0, [1.0, 0.0, 0.0, 1.0], 0.5, 1.0);
    let paint = |evicted: bool| {
        let mut doc = paint_document(extent, "direct-feedback-evicted-page");
        paint_mut(&mut doc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| [0, 0, 255, 255]).into()));
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
        if evicted { crate::test_support::evict_published_pages(&mut r); }
        for (committed, predicted, first) in [(128.5, 384.5, true), (384.5, 640.5, false)] {
            submit_ready(&mut r, FramePacket {
                dabs: &[dab(committed), dab(predicted)],
                dab_batches: &[
                    make_batch(tid, 1, DabBatchKind::Persistent, first, false, 0, 1, style.clone(), extent),
                    make_batch(tid, 1, DabBatchKind::Preview, false, false, 1, 1, style.clone(), extent),
                ],
                ..packet(doc.scene(), extent)
            }).unwrap();
        }
        submit_settled(&mut r, FramePacket {
            dabs: &[dab(640.5)],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        });
        canonical_pixels(&mut r)
    };
    let loaded = paint(false);
    for x in [128, 384, 640] {
        let center = pixel_at(&loaded, extent[0], x, 128);
        assert!(center[0] > 0.2 && center[2] > 0.2 && center[3] > 0.99, "paint mixes with the canvas at {x}: {center:?}");
    }
    assert_eq!(paint(true), loaded);
}

#[test]
fn wet_stamp_prepares_f32_pipeline_for_faint_8bit_dab() {
    use layer_core::BrushWetMix;

    let extent = [128u32, 128u32];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let reference = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r = crate::test_support::staged_renderer(&reference, color);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 32.0;
    brush.opacity = 1.0;
    brush.hardness = 1.0;
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.color_rgba_linear = [1.0, 0.5, 0.0, 1.0];
    brush.wet_mix = BrushWetMix { dilution: 0.5, pull: 0.5, ..Default::default() };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut dab = make_dab([64.0, 64.0], 16.0, [1.0, 0.5, 0.0, 1.0], 0.00001, 1.0);
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    dab.dilution = brush.wet_mix.dilution;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let center = canonical_pixels(&mut r)[64 * extent[0] as usize + 64];
    assert!(center[3].is_finite(), "faint 8-bit wet dab must complete cleanly, got {center:?}");
}

#[test]
fn wet_stamp_16bit_preserves_untouched_pixels_and_uses_f32_storage() {
    use layer_core::BrushWetMix;

    let extent = [128u32, 128u32];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U16 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();

    let gray_code = 49152u16;
    let gray_lin = RgbSpace::Srgb.decode(f64::from(gray_code) / 65535.0) as f32;
    let base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let base_dab = make_dab([64.0, 64.0], 128.0, [gray_lin, gray_lin, gray_lin, 1.0], 1.0, 1.0);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[base_dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, base_style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let before_untouched = canonical_pixels(&mut r)[56 * extent[0] as usize + 56];
    let before_code = (RgbSpace::Srgb.encode(f64::from(before_untouched[0])).clamp(0.0, 1.0) * 65535.0).round() as u16;
    assert_eq!(before_code, gray_code, "baseline 16-bit gray pixel must start at code {gray_code}");

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 16.0;
    brush.opacity = 1.0;
    brush.hardness = 1.0;
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
    brush.wet_mix = BrushWetMix { dilution: 0.5, pull: 0.5, ..Default::default() };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut dab = make_dab([16.0, 16.0], 8.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    dab.dilution = brush.wet_mix.dilution;

    submit_ready(
        &mut r,
        FramePacket {
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    assert_eq!(
        r.stamp.active_storage_mode(),
        Some((StorageMode::ColorF32, None)),
        "16-bit wet stamp must use ColorF32 storage without half-float round trip"
    );

    submit_settled(
        &mut r,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let after = canonical_pixels(&mut r);
    let untouched = after[56 * extent[0] as usize + 56];
    let after_code = (RgbSpace::Srgb.encode(f64::from(untouched[0])).clamp(0.0, 1.0) * 65535.0).round() as u16;
    assert_eq!(
        after_code, gray_code,
        "untouched 16-bit pixel in same 64x64 slot must stay at code {gray_code}, got {after_code}"
    );
    let covered = after[16 * extent[0] as usize + 16];
    assert!(covered[0] > covered[1] + 0.1, "covered pixel must receive wet paint, got {covered:?}");
}

#[test]
fn wet_stamp_honours_uniform_max_and_gradual_accumulation() {
    use layer_core::BrushWetMix;

    let extent = [128u32, 64u32];
    let doc = paint_document(extent, "wet-accum");
    let tid = target(&doc);
    let run = |rule: BrushAccumulation, dabs: &[Dab], wet_mix: BrushWetMix| -> [f32; 4] {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 48.0;
        brush.opacity = 1.0;
        brush.hardness = 1.0;
        brush.grain = None;
        brush.rendering.accumulation = rule;
        brush.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
        brush.wet_mix = wet_mix;
        assert!(brush.mixes_stamp_paint(), "accumulation test must run on active wet stamp path");
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        submit_settled(
            &mut r,
            FramePacket {
                reset_layers: true,
                dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
                ..packet(doc.scene(), extent)
            },
        );
        canonical_pixels(&mut r)[32 * extent[0] as usize + 64]
    };

    let mut u_dab = make_dab([64.0, 32.0], 24.0, [1.0, 0.0, 0.0, 0.25], 1.0, 1.0);
    u_dab.contact = [1.0, 0.0, 0.0, 1.0];
    u_dab.material[1] = 0.5;
    let u_px = run(
        BrushAccumulation::Uniform,
        &[u_dab, u_dab, u_dab],
        BrushWetMix { dilution: 0.0, charge: 1.0, attack: 1.0, pull: 0.5, ..Default::default() },
    );
    assert!(
        (u_px[3] - 0.25).abs() < 0.02,
        "Uniform wet stamp must respect 0.25 opacity cap, got alpha={}",
        u_px[3]
    );

    let mut m_dab = make_dab([64.0, 32.0], 24.0, [1.0, 0.0, 0.0, 1.0], 0.4, 1.0);
    m_dab.contact = [1.0, 0.0, 0.0, 1.0];
    m_dab.material[1] = 0.5;
    let m_px = run(
        BrushAccumulation::Max,
        &[m_dab, m_dab],
        BrushWetMix { dilution: 0.0, charge: 1.0, attack: 1.0, pull: 0.5, ..Default::default() },
    );
    assert!(
        (m_px[3] - 0.4).abs() < 0.02,
        "Max wet stamp must stay at 0.4 across overlapping dabs, got alpha={}",
        m_px[3]
    );

    let mut g_dab = make_dab([64.0, 32.0], 24.0, [1.0, 0.0, 0.0, 1.0], 0.5, 1.0);
    g_dab.contact = [1.0, 0.0, 0.0, 1.0];
    g_dab.material[1] = 0.5;
    let g_px = run(
        BrushAccumulation::Gradual,
        &[g_dab, g_dab],
        BrushWetMix { dilution: 0.0, charge: 1.0, attack: 1.0, pull: 0.5, ..Default::default() },
    );
    assert!(
        (g_px[3] - 0.625).abs() < 0.02,
        "Gradual wet stamp two 0.5 dabs must reach 0.625 (not Flow 0.75), got alpha={}",
        g_px[3]
    );
}

#[test]
fn wet_stamp_honours_behind_blend_per_stroke_grain_threshold_and_edges() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::BrushWetMix;

    let extent = [128u32, 64u32];
    let mut doc = paint_document(extent, "wet-resolve-steps");
    let half_blue = rgba8_source(extent, |x, _| if x < 64 { [0, 0, 255, 255] } else { [0, 0, 0, 0] });
    paint_mut(&mut doc).base = Some(PaintBase::new(half_blue.into()));
    let tid = target(&doc);

    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut behind_brush = default_brush(DefaultBrushPreset::Paintbrush);
    behind_brush.diameter = 48.0;
    behind_brush.opacity = 1.0;
    behind_brush.hardness = 1.0;
    behind_brush.grain = None;
    behind_brush.rendering.accumulation = BrushAccumulation::Flow;
    behind_brush.rendering.blend_mode = BrushBlendMode::Behind;
    behind_brush.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    behind_brush.wet_mix = BrushWetMix { dilution: 0.5, pull: 0.5, ..Default::default() };
    let mut dab = make_dab([64.0, 32.0], 24.0, [1.0, 1.0, 0.0, 1.0], 1.0, 1.0);
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    dab.dilution = behind_brush.wet_mix.dilution;
    dab.material[1] = behind_brush.wet_mix.pull;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&behind_brush, StrokeTool::Brush), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    let opaque_side = px[32 * extent[0] as usize + 50];
    let empty_side = px[32 * extent[0] as usize + 78];
    assert!(
        opaque_side[0] < 0.02 && opaque_side[1] < 0.02 && opaque_side[2] > 0.95 && opaque_side[3] > 0.99,
        "Behind wet stamp must not paint over opaque blue, got {opaque_side:?}"
    );
    assert!(
        empty_side[0] > 0.5 && empty_side[1] > 0.5 && empty_side[3] > 0.5,
        "Behind wet stamp must paint transparent area, got {empty_side:?}"
    );

    let semi_doc = paint_document(extent, "wet-behind-semi");
    let stid = target(&semi_doc);
    let mut semi_r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let semi_base_dab = make_dab([64.0, 32.0], 48.0, [0.0, 0.0, 1.0, 1.0], 0.5, 1.0);
    submit_settled(
        &mut semi_r,
        FramePacket {
            reset_layers: true,
            dabs: &[semi_base_dab],
            dab_batches: &[make_batch(
                stid,
                1,
                DabBatchKind::Persistent,
                true,
                true,
                0,
                1,
                stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal),
                extent,
            )],
            ..packet(semi_doc.scene(), extent)
        },
    );
    let mut semi_behind = default_brush(DefaultBrushPreset::Paintbrush);
    semi_behind.diameter = 48.0;
    semi_behind.opacity = 1.0;
    semi_behind.hardness = 1.0;
    semi_behind.grain = None;
    semi_behind.rendering.accumulation = BrushAccumulation::Flow;
    semi_behind.rendering.blend_mode = BrushBlendMode::Behind;
    semi_behind.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    semi_behind.wet_mix = BrushWetMix { dilution: 0.0, charge: 1.0, attack: 1.0, pull: 0.5, ..Default::default() };
    assert!(semi_behind.mixes_stamp_paint());
    let mut sdab = make_dab([64.0, 32.0], 24.0, [1.0, 1.0, 0.0, 1.0], 0.25, 1.0);
    sdab.contact = [1.0, 0.0, 0.0, 1.0];
    sdab.material[1] = semi_behind.wet_mix.pull;
    submit_settled(
        &mut semi_r,
        FramePacket {
            dabs: &[sdab],
            dab_batches: &[make_batch(stid, 2, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&semi_behind, StrokeTool::Brush), extent)],
            ..packet(semi_doc.scene(), extent)
        },
    );
    let semi_px = canonical_pixels(&mut semi_r)[32 * extent[0] as usize + 64];
    assert!(
        (semi_px[3] - 0.625).abs() < 0.015
            && (semi_px[0] - 0.094).abs() < 0.015
            && (semi_px[2] - 0.531).abs() < 0.015,
        "Behind wet stamp on 0.5 base at 0.25 coverage (pull=0.5, fresh 0.6 filling a half-full load to 0.8) must give ~[0.094, 0.094, 0.531, 0.625], got {semi_px:?}"
    );

    let empty_doc = paint_document(extent, "wet-resolve-empty");
    let etid = target(&empty_doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let black_id = AssetId::from("test:wet-black-grain");
    let black_bytes = vec![0u8; 32 * 32];
    r.prepare_asset(
        &black_id,
        HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &black_bytes },
    )
    .unwrap();
    let mut grain_brush = default_brush(DefaultBrushPreset::Paintbrush);
    grain_brush.diameter = 48.0;
    grain_brush.opacity = 1.0;
    grain_brush.hardness = 1.0;
    grain_brush.rendering.accumulation = BrushAccumulation::Flow;
    grain_brush.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
    grain_brush.wet_mix = BrushWetMix { dilution: 0.3, pull: 0.0, ..Default::default() };
    grain_brush.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(black_id),
        placement: GrainPlacement::PerStroke,
        mode: GrainBlendMode::Multiply,
        ..Default::default()
    });
    let mut gdab = make_dab([64.0, 32.0], 24.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    gdab.contact = [1.0, 0.0, 0.0, 1.0];
    gdab.dilution = grain_brush.wet_mix.dilution;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[gdab],
            dab_batches: &[make_batch(etid, 1, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&grain_brush, StrokeTool::Brush), extent)],
            ..packet(empty_doc.scene(), extent)
        },
    );
    let grain_center = canonical_pixels(&mut r)[32 * extent[0] as usize + 64];
    assert!(
        grain_center[3] <= 0.01,
        "PerStroke black Multiply grain at full depth must zero wet stamp coverage, got {grain_center:?}"
    );

    let mut thresh_brush = default_brush(DefaultBrushPreset::Paintbrush);
    thresh_brush.diameter = 48.0;
    thresh_brush.opacity = 1.0;
    thresh_brush.hardness = 0.0;
    thresh_brush.grain = None;
    thresh_brush.rendering.accumulation = BrushAccumulation::Flow;
    thresh_brush.rendering.alpha_threshold = 0.5;
    thresh_brush.rendering.anti_aliasing = false;
    thresh_brush.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
    thresh_brush.wet_mix = BrushWetMix { dilution: 0.2, pull: 0.0, ..Default::default() };
    let mut tdab = make_dab([64.0, 32.0], 24.0, [1.0, 0.0, 0.0, 1.0], 1.0, 0.0);
    tdab.contact = [1.0, 0.0, 0.0, 1.0];
    tdab.dilution = thresh_brush.wet_mix.dilution;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[tdab],
            dab_batches: &[make_batch(etid, 2, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&thresh_brush, StrokeTool::Brush), extent)],
            ..packet(empty_doc.scene(), extent)
        },
    );
    let tpx = canonical_pixels(&mut r);
    let outer = tpx[32 * extent[0] as usize + 84];
    let inner = tpx[32 * extent[0] as usize + 64];
    assert!(outer[3] == 0.0, "Alpha threshold must clip low-coverage outer wet pixels, got {outer:?}");
    assert!(inner[3] > 0.5, "Alpha threshold must preserve high-coverage center, got {inner:?}");

    let mut plain_brush = default_brush(DefaultBrushPreset::Paintbrush);
    plain_brush.diameter = 48.0;
    plain_brush.opacity = 1.0;
    plain_brush.hardness = 0.8;
    plain_brush.grain = None;
    plain_brush.rendering.accumulation = BrushAccumulation::Flow;
    plain_brush.color_rgba_linear = [0.9, 0.7, 0.5, 1.0];
    plain_brush.wet_mix = BrushWetMix { dilution: 0.2, pull: 0.0, ..Default::default() };
    let mut edge_brush = plain_brush.clone();
    edge_brush.rendering.wet_edge = 0.9;
    let mut edab = make_dab([64.0, 32.0], 24.0, [0.9, 0.7, 0.5, 1.0], 0.8, 0.8);
    edab.contact = [1.0, 0.0, 0.0, 1.0];
    edab.dilution = plain_brush.wet_mix.dilution;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[edab],
            dab_batches: &[make_batch(etid, 3, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&plain_brush, StrokeTool::Brush), extent)],
            ..packet(empty_doc.scene(), extent)
        },
    );
    let no_edge_px = canonical_pixels(&mut r);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[edab],
            dab_batches: &[make_batch(etid, 4, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&edge_brush, StrokeTool::Brush), extent)],
            ..packet(empty_doc.scene(), extent)
        },
    );
    let with_edge_px = canonical_pixels(&mut r);
    let rim_plain = no_edge_px[32 * extent[0] as usize + 85];
    let rim_edge = with_edge_px[32 * extent[0] as usize + 85];
    let plain_luma = if rim_plain[3] > 1e-4 { rim_plain[0] / rim_plain[3] } else { 0.0 };
    let edge_luma = if rim_edge[3] > 1e-4 { rim_edge[0] / rim_edge[3] } else { 0.0 };
    assert!(
        edge_luma < plain_luma && rim_edge[3] > rim_plain[3] + 0.1,
        "A wet edge must darken the rim of a mixing stamp: plain={rim_plain:?} edge={rim_edge:?}"
    );

    let mut white_doc = paint_document(extent, "wet-mult");
    let light_gray = rgba8_source(extent, |_, _| [204, 204, 204, 255]);
    paint_mut(&mut white_doc).base = Some(PaintBase::new(light_gray.into()));
    let wtid = target(&white_doc);
    let mut mult_brush = default_brush(DefaultBrushPreset::Paintbrush);
    mult_brush.diameter = 48.0;
    mult_brush.opacity = 1.0;
    mult_brush.hardness = 1.0;
    mult_brush.grain = None;
    mult_brush.rendering.accumulation = BrushAccumulation::Uniform;
    mult_brush.rendering.blend_mode = BrushBlendMode::Multiply;
    mult_brush.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
    mult_brush.wet_mix = BrushWetMix { dilution: 0.0, pull: 0.0, ..Default::default() };
    let mut mdab = make_dab([64.0, 32.0], 24.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    mdab.contact = [1.0, 0.0, 0.0, 1.0];
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[mdab],
            dab_batches: &[make_batch(wtid, 5, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&mult_brush, StrokeTool::Brush), extent)],
            ..packet(white_doc.scene(), extent)
        },
    );
    let mult_px = canonical_pixels(&mut r)[32 * extent[0] as usize + 64];
    assert!(
        mult_px[0] > 0.5 && mult_px[0] < 0.72 && mult_px[1] < 0.02 && mult_px[2] < 0.02,
        "Uniform Multiply wet stamp must multiply against base (~0.60, 0, 0), got {mult_px:?}"
    );
}

#[test]
fn wet_stamp_flipped_tip_matches_deposit_axes() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::BrushWetMix;

    let extent = [128u32, 64u32];
    let mut doc = paint_document(extent, "wet-flip-x");
    let split = rgba8_source(extent, |x, _| if x < 64 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
    paint_mut(&mut doc).base = Some(PaintBase::new(split.into()));
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 48.0;
    brush.opacity = 1.0;
    brush.hardness = 1.0;
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.wet_mix = BrushWetMix {
        dilution: 1.0,
        charge: 0.0,
        attack: 0.0,
        pull: 0.0,
        blur: 0.0,
        ..Default::default()
    };
    let mut dab = make_dab([64.0, 32.0], 24.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    dab.texture_sign = [-1.0, 1.0];
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    dab.dilution = brush.wet_mix.dilution;
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px = canonical_pixels(&mut r);
    let red_side = px[32 * extent[0] as usize + 52];
    let blue_side = px[32 * extent[0] as usize + 76];
    assert!(
        red_side[0] > 0.9 && red_side[2] < 0.05 && blue_side[2] > 0.9 && blue_side[0] < 0.05,
        "horizontally flipped stationary wet dab must not mirror red/blue boundary: red_side={red_side:?} blue_side={blue_side:?}"
    );
}

#[test]
fn wet_stamp_frame_split_matches_single_batch() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};

    let extent = [128u32, 64u32];
    let mut doc = paint_document(extent, "wet-frame-split");
    let blue = rgba8_source(extent, |_, _| [0, 0, 255, 255]);
    paint_mut(&mut doc).base = Some(PaintBase::new(blue.into()));
    let tid = target(&doc);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 48.0;
    brush.opacity = 1.0;
    brush.hardness = 1.0;
    brush.spacing = 0.05;
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    brush.wet_mix = BrushWetMix {
        dilution: 0.5,
        charge: 1.0,
        attack: 1.0,
        pull: 0.0,
        mix_space: ColorMixSpace::LinearRgb,
        ..Default::default()
    };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let make_pt = |i: usize| {
        let mut d = make_dab([48.0 + i as f32 * 2.4, 32.0], 24.0, [1.0, 1.0, 0.0, 1.0], 1.0, 1.0);
        d.contact = [1.0, 0.0, i as f32 * 0.05, 1.0];
        d.dilution = style.wet_mix.dilution;
        d
    };
    let dabs2 = [make_pt(0), make_pt(1)];
    let dabs5 = [make_pt(0), make_pt(1), make_pt(2), make_pt(3), make_pt(4)];

    let mut r_single = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(
        &mut r_single,
        FramePacket {
            reset_layers: true,
            dabs: &dabs2,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let single2 = canonical_pixels(&mut r_single);

    let mut r_split = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_ready(
        &mut r_split,
        FramePacket {
            reset_layers: true,
            dabs: &dabs2[0..1],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_ready(
        &mut r_split,
        FramePacket {
            dabs: &dabs2[1..2],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r_split,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let split2 = canonical_pixels(&mut r_split);
    assert_eq!(single2, split2, "2-dab wet stroke split across frames must match single batch");

    submit_settled(
        &mut r_single,
        FramePacket {
            reset_layers: true,
            dabs: &dabs5,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, 5, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let single5 = canonical_pixels(&mut r_single);

    let splits: &[(usize, usize)] = &[(0, 1), (1, 2), (2, 3), (3, 5)];
    for (idx, &(a, b)) in splits.iter().enumerate() {
        submit_ready(
            &mut r_split,
            FramePacket {
                reset_layers: idx == 0,
                dabs: &dabs5[a..b],
                dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, idx == 0, false, 0, (b - a) as u32, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        )
        .unwrap();
    }
    submit_settled(
        &mut r_split,
        FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let split5 = canonical_pixels(&mut r_split);
    assert_eq!(single5, split5, "5-dab wet stroke split across frames must match single batch");
}

#[test]
fn wet_stamp_strip_shows_two_tone_mixed_color_and_matches_canvas_grain_mip() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};
    const GROUND: [f32; 4] = [0.02, 0.12, 0.85, 1.0];
    const SHADE: [f32; 4] = [0.15; 4];

    let extent = [128u32, 64u32];
    let ground_srgb = [0, 1, 2].map(|c| (RgbSpace::Srgb.encode(f64::from(GROUND[c])).clamp(0.0, 1.0) * 255.0).round() as u8);
    let mut doc = paint_document(extent, "wet-strip-two-tone");
    let two_tone = rgba8_source(extent, |x, _| {
        if x < extent[0] / 2 { [ground_srgb[0], ground_srgb[1], ground_srgb[2], 255] } else { [0, 0, 0, 0] }
    });
    paint_mut(&mut doc).base = Some(PaintBase::new(two_tone.into()));
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();

    let render_pair = |r: &mut WgpuRasterizer, req_id: u64, mix: ColorMixSpace, dilution: f32, ground: [f32; 4]| -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 24.0;
        brush.opacity = 1.0;
        brush.hardness = 1.0;
        brush.spacing = 0.15;
        brush.grain = None;
        brush.rendering.accumulation = BrushAccumulation::Flow;
        brush.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
        brush.wet_mix = BrushWetMix { dilution, charge: 1.0, attack: 1.0, pull: 0.4, mix_space: mix, ..Default::default() };
        let pts: Vec<layer_core::StrokePoint> = (0..=14)
            .map(|i| layer_core::StrokePoint {
                position: Point { x: 20.0 + i as f32 * 6.0, y: 32.0 },
                pressure: 1.0,
                tilt: [0.0, 0.0],
                twist: 0.0,
                elapsed_micros: i as u32 * 8_000,
            })
            .collect();
        let mut stroke = layer_core::Stroke::new(StrokeId(req_id), tid, StrokeTool::Brush, brush.clone(), pts).unwrap();
        stroke.pen_up = true;
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let canvas_dabs = layer_render::stamp_expand_wet_dabs(&style, &dabs, &mut None);
        submit_settled(
            r,
            FramePacket {
                reset_layers: true,
                dabs: &canvas_dabs,
                dab_batches: &[make_batch(tid, req_id, DabBatchKind::Persistent, true, true, 0, canvas_dabs.len() as u32, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            },
        );
        let canvas_rgba: Vec<[u8; 4]> = canonical_pixels(r)
            .into_iter()
            .map(|p| {
                let a = p[3].clamp(0.0, 1.0);
                let enc = |c: f32| {
                    let s = if a > 1e-5 { RgbSpace::Srgb.encode(f64::from((c / a).clamp(0.0, 1.0))) as f32 } else { 0.0 };
                    (s * a * 255.0).round() as u8
                };
                [enc(p[0]), enc(p[1]), enc(p[2]), (a * 255.0).round() as u8]
            })
            .collect();
        let req = BrushStampRequest {
            style,
            dabs,
            bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
            shape_strength: None,
            size: extent,
            colored_ground: Some(ground),
            pad: false,
        };
        while !r.request_brush_stamp(req_id, &req).unwrap() {
            r.advance_papers(true, None).unwrap();
        }
        let prev = loop {
            if let Some(res) = r.take_brush_stamp() { break res.unwrap(); }
            r.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).ok();
        };
        assert_eq!(prev.stride, extent[0] * 4, "colored wet strip must return RGBA8 bytes");
        let strip_rgba: Vec<[u8; 4]> = prev.bytes.as_chunks::<4>().0.to_vec();
        (canvas_rgba, strip_rgba)
    };

    let (paint_canvas, paint_strip) = render_pair(&mut r, 201, ColorMixSpace::Paint, 0.5, GROUND);
    let (lin_canvas, lin_strip) = render_pair(&mut r, 202, ColorMixSpace::LinearRgb, 0.5, GROUND);
    let (_, dil_low_strip) = render_pair(&mut r, 203, ColorMixSpace::Paint, 0.15, GROUND);
    let (_, dil_high_strip) = render_pair(&mut r, 204, ColorMixSpace::Paint, 0.85, GROUND);
    let (_, shade_strip) = render_pair(&mut r, 205, ColorMixSpace::Paint, 0.5, SHADE);
    assert_eq!(shade_strip[2 * extent[0] as usize + 2], [38; 4], "a translucent ground stays translucent and premultiplied");
    assert_eq!(shade_strip[3 * extent[0] as usize - 3], [0; 4], "the right half stays clear under a translucent ground");

    let idx = 32 * extent[0] as usize + 32;
    let painted = paint_strip[2 * extent[0] as usize + 2];
    assert!((0..3).all(|c| painted[c].abs_diff(ground_srgb[c]) <= 1) && painted[3] == 255,
        "the strip lays the requested ground on its left half: {painted:?} vs {ground_srgb:?}");
    assert_eq!(paint_strip[3 * extent[0] as usize - 3], [0; 4], "the right half stays clear");
    let p_px = paint_strip[idx];
    let l_px = lin_strip[idx];
    assert!(
        p_px[1] > p_px[0].saturating_add(20) && p_px[1] > p_px[2].saturating_add(20),
        "Paint strip yellow over blue ground must be green, got {p_px:?}"
    );
    assert!(
        p_px[1].saturating_sub(p_px[0]) > l_px[1].saturating_sub(l_px[0]).saturating_add(20),
        "Paint strip must be visibly greener than Linear strip: paint={p_px:?} linear={l_px:?}"
    );
    let dil_diff = (0..3).map(|c| dil_low_strip[idx][c].abs_diff(dil_high_strip[idx][c])).max().unwrap();
    assert!(
        dil_diff > 40,
        "Changing dilution must visibly change strip color: low={:?} high={:?}",
        dil_low_strip[idx], dil_high_strip[idx]
    );
    for (name, c_px, s_px) in [("Paint", &paint_canvas, &paint_strip), ("Linear", &lin_canvas, &lin_strip)] {
        let mut sq = 0.0_f64;
        for (a, b) in c_px.iter().zip(s_px) {
            for ch in 0..4 {
                let d = f64::from(a[ch]) - f64::from(b[ch]);
                sq += d * d;
            }
        }
        let rms = (sq / (c_px.len() * 4) as f64).sqrt();
        assert!(rms <= 4.0, "{name} colored wet strip must match canvas RGBA, rms={rms:.2} u8");
    }

    let mip_extent = [64u32, 64u32];
    let mip_doc = paint_document(mip_extent, "wet-strip-grain-mip");
    let mtid = target(&mip_doc);
    let stripe_id = AssetId::from("test:wet-strip-4px-stripe");
    let stripe_bytes: Vec<u8> = (0..32)
        .flat_map(|_| (0..32).map(|x| if x % 4 == 0 { 255u8 } else { 0u8 }))
        .collect();
    r.prepare_asset(
        &stripe_id,
        HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &stripe_bytes },
    )
    .unwrap();
    let mut mip_brush = default_brush(DefaultBrushPreset::Paintbrush);
    mip_brush.diameter = 48.0;
    mip_brush.opacity = 1.0;
    mip_brush.hardness = 1.0;
    mip_brush.rendering.accumulation = BrushAccumulation::Flow;
    mip_brush.color_rgba_linear = [1.0, 0.0, 0.0, 1.0];
    mip_brush.wet_mix = BrushWetMix { dilution: 0.2, pull: 0.0, ..Default::default() };
    mip_brush.grain = Some(BrushGrain {
        depth: 1.0,
        texture: Some(stripe_id),
        scale: 0.25,
        rotation_radians: 0.0,
        placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply,
        ..Default::default()
    });
    let mut mdab = make_dab([32.0, 32.0], 24.0, [1.0, 0.0, 0.0, 1.0], 1.0, 1.0);
    mdab.material[0] = 1.0;
    mdab.contact = [1.0, 0.0, 0.0, 1.0];
    mdab.dilution = mip_brush.wet_mix.dilution;
    let mstyle = DabStyle::for_brush(&mip_brush, StrokeTool::Brush);
    submit_settled(
        &mut r,
        FramePacket {
            reset_layers: true,
            dabs: &[mdab],
            dab_batches: &[make_batch(mtid, 205, DabBatchKind::Persistent, true, true, 0, 1, mstyle.clone(), mip_extent)],
            ..packet(mip_doc.scene(), mip_extent)
        },
    );
    let canvas_center_a = (canonical_pixels(&mut r)[32 * 64 + 32][3].clamp(0.0, 1.0) * 255.0).round() as u8;
    let mreq = BrushStampRequest {
        style: mstyle,
        dabs: vec![mdab],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 64.0, y: 64.0 } },
        shape_strength: None,
        size: mip_extent,
        colored_ground: None,
        pad: false,
    };
    while !r.request_brush_stamp(206, &mreq).unwrap() {
        r.advance_papers(true, None).unwrap();
    }
    let mprev = loop {
        if let Some(res) = r.take_brush_stamp() { break res.unwrap(); }
        r.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None }).ok();
    };
    let strip_center_a = mprev.bytes[32 * 64 + 32];
    assert!(
        canvas_center_a > 30 && strip_center_a.abs_diff(canvas_center_a) <= 4,
        "1:1 wet strip must use canvas grain mip level: canvas={canvas_center_a} strip={strip_center_a}"
    );
}

fn second_tip_style(join: layer_core::SecondBrushJoin, strength: f32, tip: BrushTip) -> DabStyle {
    let mut style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    if join.is_active() {
        let mut sec_style = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sec_style.tip = tip;
        style.second_brush = Some(Box::new(layer_render::SecondBrushStyle { style: sec_style, join, strength }));
    }
    style
}

fn second_tip_image(r: &mut WgpuRasterizer, name: &'static str, value: impl Fn(f32) -> u8) -> BrushTip {
    let id = AssetId::from(name);
    let bytes: Vec<u8> = (0..32 * 32)
        .map(|i| value(((i % 32) as f32 - 15.5).hypot((i / 32) as f32 - 15.5) / 16.0))
        .collect();
    r.prepare_asset(&id, HostImage { width: 32, height: 32, stride: 32, format: PixelFormat::R8Unorm, bytes: &bytes }).unwrap();
    BrushTip::Mask(id)
}

fn second_hit(x: f32, y: f32, radius: f32) -> Dab {
    Dab::second_tip(Point { x, y }, [radius, radius], [1.0, 0.0], 0, 0.0)
}

fn paint_frames(r: &mut WgpuRasterizer, doc: &Document, extent: [u32; 2], style: &DabStyle, frames: &[Vec<Dab>]) -> Vec<[f32; 4]> {
    let tid = target(doc);
    for (index, dabs) in frames.iter().enumerate() {
        let batch = make_batch(tid, 7, DabBatchKind::Persistent, index == 0, false, 0, dabs.len() as u32, style.clone(), extent);
        submit_ready(r, FramePacket { dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) }).unwrap();
    }
    let live = canonical_pixels(r);
    let close = make_batch(tid, 7, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent);
    submit_settled(r, FramePacket { dabs: &[], dab_batches: &[close], ..packet(doc.scene(), extent) });
    let merged = canonical_pixels(r);
    assert_eq!(live, merged, "a second tip stroke must merge exactly as it showed live");
    merged
}

fn second_tip_expected(join: layer_core::SecondBrushJoin, p: f32, s: f32, k: f32) -> f32 {
    let damp = |j: f32| p.min(j) + (p / (4.0 / 255.0)).clamp(0.0, 1.0) * (j - p).max(0.0);
    match join {
        layer_core::SecondBrushJoin::Multiply => p * (1.0 - k + k * s),
        layer_core::SecondBrushJoin::LinearHeight => p + ((p * (2.0 - s)).min(1.0) - p) * k,
        layer_core::SecondBrushJoin::LinearLight => p + (damp((p + 2.0 * s - 1.0).clamp(0.0, 1.0)) - p) * k,
        _ => p + (p.min(s).min((3.0 * p + s - 1.0).clamp(0.0, 1.0)) - p) * k,
    }
}

#[test]
fn second_tip_off_and_dropped_hits_leave_pixels_unchanged() {
    use layer_core::SecondBrushJoin::*;
    let extent = [256, 128];
    let doc = doc_with_color(extent, DocumentColor::default());
    let primaries: Vec<Dab> = (0..40).map(|i| make_dab([20.0 + 5.0 * i as f32, 64.0], 14.0, [0.2, 0.5, 0.8, 1.0], 0.7, 0.6)).collect();
    let hits: Vec<Dab> = (0..20).map(|i| second_hit(24.0 + 10.0 * i as f32, 64.0, 18.0)).collect();
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let plain = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let baseline = paint_frames(&mut r, &doc, extent, &plain, std::slice::from_ref(&primaries));
    let tip = second_tip_image(&mut r, "test:second-off", |_| 255);
    let with_hits: Vec<Dab> = primaries.iter().chain(&hits).copied().collect();
    for style in [plain.clone(), second_tip_style(Off, 1.0, tip.clone()), second_tip_style(Multiply, 0.0, tip.clone())] {
        let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
        second_tip_image(&mut r, "test:second-off", |_| 255);
        assert_eq!(paint_frames(&mut r, &doc, extent, &style, std::slice::from_ref(&with_hits)), baseline, "{:?}", style.second_brush);
        assert!(r.stamp.pools[StorageMode::Scalar.index()].as_ref().is_none_or(|pool| pool.active_slots() == 0));
    }
}

#[test]
fn second_tip_multiply_and_linear_height_match_their_equations_on_scalar_and_colour_strokes() {
    use layer_core::SecondBrushJoin::*;
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    for (join, p, byte, k) in [
        (Multiply, 0.8, 64u8, 0.5),
        (Multiply, 0.6, 200, 1.0),
        (Wash, 0.25, 102, 1.0),
        (Wash, 0.7, 128, 0.6),
        (LinearLight, 0.8, 64, 1.0),
        (LinearLight, 0.3, 200, 0.5),
        (LinearLight, 2.0 / 255.0, 255, 1.0),
    ] {
        for varied in [false, true] {
            let doc = doc_with_color(extent, color);
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            let tip = second_tip_image(&mut r, "test:second-flat", |_| byte);
            let style = second_tip_style(join, k, tip);
            let mut dabs = vec![make_dab([64.0, 64.0], 40.0, [0.2, 0.4, 0.6, 1.0], p, 1.0)];
            if varied {
                dabs.push(make_dab([64.0, 64.0], 40.0, [0.6, 0.4, 0.2, 1.0], p, 1.0));
            }
            dabs.push(second_hit(64.0, 64.0, 30.0));
            let tid = target(&doc);
            let batch = make_batch(tid, 7, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent);
            submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) }).unwrap();
            let storage = r.stamp.active.as_ref().unwrap().storage;
            assert_eq!(storage == StorageMode::Scalar, !varied, "{join:?} varied={varied}");
            let pixels = paint_frames(&mut r, &doc, extent, &style, &[]);
            let expected = second_tip_expected(join, p, f32::from(byte) / 255.0, k);
            for (x, y) in [(64, 64), (52, 70), (76, 58)] {
                let a = pixel_at(&pixels, extent[0], x, y)[3];
                assert!((a - expected).abs() < 2e-3, "{join:?} {storage:?} P={p} byte={byte} k={k} at ({x},{y}): {a} != {expected}");
            }
            assert_eq!(pixel_at(&pixels, extent[0], 64, 64)[3] > 0.0, expected > 0.0);
        }
    }
}

#[test]
fn second_tip_hits_give_the_same_pixels_however_batches_split_them() {
    let extent = [256, 128];
    let doc = doc_with_color(extent, DocumentColor::default());
    let primaries: Vec<Dab> = (0..44).map(|i| make_dab([20.0 + 5.0 * i as f32, 64.0 + (i % 3) as f32], 14.0, [0.8, 0.3, 0.1, 1.0], 0.5, 0.7)).collect();
    let hits: Vec<Dab> = (0..22).map(|i| second_hit(22.0 + 10.0 * i as f32, 62.0 + (i % 4) as f32, 16.0)).collect();
    for join in [layer_core::SecondBrushJoin::Multiply, layer_core::SecondBrushJoin::Wash] {
        let mut runs: Vec<(&str, Vec<[f32; 4]>)> = Vec::new();
        let interleaved: Vec<Dab> = primaries.chunks(2).zip(hits.iter()).flat_map(|(p, h)| p.iter().copied().chain([*h])).collect();
        let (p1, p2) = primaries.split_at(20);
        let (h1, h2) = hits.split_at(9);
        let layouts: [(&str, Vec<Vec<Dab>>); 4] = [
            ("one batch", vec![primaries.iter().chain(&hits).copied().collect()]),
            ("hits first", vec![hits.clone(), primaries.clone()]),
            ("split", vec![h1.iter().chain(p1).copied().collect(), p2.iter().chain(h2).copied().collect()]),
            ("interleaved", vec![interleaved]),
        ];
        for (name, frames) in layouts {
            let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
            let tip = second_tip_image(&mut r, "test:second-dome", |d| ((1.0 - d).clamp(0.0, 1.0) * 255.0) as u8);
            let style = second_tip_style(join, 0.8, tip);
            runs.push((name, paint_frames(&mut r, &doc, extent, &style, &frames)));
        }
        let plain_alpha: f32 = runs[0].1.iter().map(|p| p[3]).sum();
        assert!(plain_alpha > 100.0, "{join:?} must paint");
        for (name, pixels) in &runs[1..] {
            assert!(pixels == &runs[0].1, "{join:?} {name} differs from one batch");
        }
    }
}

#[test]
fn second_tip_prediction_withdraws_to_the_committed_field() {
    let extent = [256, 128];
    let doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let tip = second_tip_image(&mut r, "test:second-solid", |_| 255);
    let style = second_tip_style(layer_core::SecondBrushJoin::Multiply, 1.0, tip);
    let mut committed: Vec<Dab> = (0..36).map(|i| make_dab([20.0 + 5.0 * i as f32, 64.0], 14.0, [0.1, 0.6, 0.3, 1.0], 0.9, 0.8)).collect();
    committed.extend((0..6).map(|i| second_hit(24.0 + 10.0 * i as f32, 64.0, 18.0)));
    let b1 = make_batch(tid, 7, DabBatchKind::Persistent, true, false, 0, committed.len() as u32, style.clone(), extent);
    submit_ready(&mut r, FramePacket { dabs: &committed, dab_batches: &[b1], ..packet(doc.scene(), extent) }).unwrap();
    let before = canonical_pixels(&mut r);
    assert!(pixel_at(&before, extent[0], 40, 64)[3] > 0.5);
    assert_eq!(pixel_at(&before, extent[0], 150, 64)[3], 0.0);

    let mut predicted: Vec<Dab> = (0..6).map(|i| second_hit(110.0 + 12.0 * i as f32, 64.0, 18.0)).collect();
    predicted.extend((0..4).map(|i| make_dab([200.0 + 5.0 * i as f32, 64.0], 14.0, [0.1, 0.6, 0.3, 1.0], 0.9, 0.8)));
    predicted.push(second_hit(206.0, 64.0, 18.0));
    let bp = make_batch(tid, 7, DabBatchKind::Preview, false, false, 0, predicted.len() as u32, style.clone(), extent);
    submit_ready(&mut r, FramePacket { dabs: &predicted, dab_batches: &[bp], ..packet(doc.scene(), extent) }).unwrap();
    assert!(!r.stamp.active.as_ref().unwrap().preview_fields[SECOND_HITS].is_empty());
    let live = canonical_pixels(&mut r);
    assert!(pixel_at(&live, extent[0], 150, 64)[3] > 0.5, "predicted hits must show over committed paint");
    assert!(pixel_at(&live, extent[0], 206, 64)[3] > 0.5, "predicted paint must take predicted hits");

    let idle = make_batch(tid, 7, DabBatchKind::Persistent, false, false, 0, 0, style.clone(), extent);
    submit_ready(&mut r, FramePacket { dabs: &[], dab_batches: &[idle], ..packet(doc.scene(), extent) }).unwrap();
    assert!(r.stamp.active.as_ref().unwrap().preview_fields[SECOND_HITS].is_empty());
    assert_eq!(canonical_pixels(&mut r), before, "withdrawn prediction must restore the committed pixels");
    assert_eq!(paint_frames(&mut r, &doc, extent, &style, &[]), before);
    complete(&r);
    r.stamp.reclaim_completed();
    assert_eq!(r.stamp.active_slots(), 0);
}

#[test]
fn second_tip_stroke_across_slot_and_page_seams_is_seamless() {
    use layer_core::SecondBrushJoin::*;
    let extent = [640, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    for (join, k) in [(Multiply, 0.75), (Wash, 0.9)] {
        let doc = doc_with_color(extent, color);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let tip = second_tip_image(&mut r, "test:second-half", |_| 128);
        let style = second_tip_style(join, k, tip);
        let mut dabs: Vec<Dab> = (0..311).map(|i| make_dab([10.0 + 2.0 * i as f32, 64.0], 20.0, [0.3, 0.3, 0.9, 1.0], 0.8, 1.0)).collect();
        dabs.extend((0..156).map(|i| second_hit(10.0 + 4.0 * i as f32, 64.0, 24.0)));
        let frames: Vec<Vec<Dab>> = dabs.chunks(97).map(<[Dab]>::to_vec).collect();
        let pixels = paint_frames(&mut r, &doc, extent, &style, &frames);
        let expected = second_tip_expected(join, 0.8, 128.0 / 255.0, k);
        for y in [56, 64, 71] {
            for x in 40..600 {
                let a = pixel_at(&pixels, extent[0], x, y)[3];
                assert!((a - expected).abs() < 2e-3, "{join:?} ({x},{y}): {a} != {expected}");
            }
        }
    }
}

fn second_tip_strip(r: &mut WgpuRasterizer, id: u64, style: DabStyle, dabs: Vec<Dab>) -> Vec<u8> {
    let req = BrushStampRequest { style, dabs, bounds: Rect::from_extent([128, 128]), shape_strength: None, size: [128, 128], colored_ground: None, pad: false };
    let deadline = Instant::now() + Duration::from_secs(15);
    while !r.request_brush_stamp(id, &req).unwrap() {
        assert!(Instant::now() < deadline, "strip compile timeout");
        std::thread::sleep(Duration::from_millis(1));
    }
    loop {
        if let Some(res) = r.take_brush_stamp() {
            return res.unwrap().bytes;
        }
        assert!(Instant::now() < deadline, "strip readback timeout");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn second_tip_preview_strip_applies_the_field_like_the_canvas() {
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let tip = second_tip_image(&mut r, "test:second-strip", |_| 128);
    let primaries: Vec<Dab> = (0..13).map(|i| make_dab([16.0 + 8.0 * i as f32, 64.0], 16.0, [0.2, 0.2, 0.2, 1.0], 0.8, 1.0)).collect();
    let hits = vec![second_hit(32.0, 64.0, 28.0)];
    let plain = stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let off = second_tip_strip(&mut r, 1, plain.clone(), primaries.clone());
    for (id, join, k) in [
        (2, layer_core::SecondBrushJoin::Multiply, 1.0f32),
        (3, layer_core::SecondBrushJoin::Wash, 0.5),
        (4, layer_core::SecondBrushJoin::LinearHeight, 1.0),
        (5, layer_core::SecondBrushJoin::LinearHeight, 0.5),
        (6, layer_core::SecondBrushJoin::LinearLight, 1.0),
        (7, layer_core::SecondBrushJoin::LinearLight, 0.5),
    ] {
        let style = second_tip_style(join, k, tip.clone());
        let dual = second_tip_strip(&mut r, id, style, primaries.iter().chain(&hits).copied().collect());
        for x in [28u32, 36, 100] {
            let p = f32::from(off[(64 * 128 + x) as usize]) / 255.0;
            let s = if x < 50 { 128.0 / 255.0 } else { 0.0 };
            let expected = second_tip_expected(join, p, s, k) * 255.0;
            let got = f32::from(dual[(64 * 128 + x) as usize]);
            assert!((got - expected).abs() <= 1.5, "{join:?} x={x}: {got} != {expected}");
        }
    }
    let half: Vec<Dab> = (0..13).map(|i| make_dab([16.0 + 8.0 * i as f32, 64.0], 16.0, [0.2, 0.2, 0.2, 1.0], 0.4, 1.0)).collect();
    let half_off = second_tip_strip(&mut r, 8, plain, half.clone());
    let dense_tip = second_tip_image(&mut r, "test:second-strip-dense", |_| 200);
    for (id, join, strip_tip, s_in) in [
        (9, layer_core::SecondBrushJoin::LinearHeight, tip, 128.0 / 255.0),
        (10, layer_core::SecondBrushJoin::LinearLight, dense_tip, 200.0 / 255.0),
    ] {
        let half_dual = second_tip_strip(
            &mut r, id, second_tip_style(join, 1.0, strip_tip),
            half.iter().chain(&hits).copied().collect(),
        );
        for x in [28u32, 100] {
            let p = f32::from(half_off[(64 * 128 + x) as usize]) / 255.0;
            let s = if x < 50 { s_in } else { 0.0 };
            let expected = second_tip_expected(join, p, s, 1.0) * 255.0;
            let got = f32::from(half_dual[(64 * 128 + x) as usize]);
            assert!((got - expected).abs() <= 1.5, "{join:?} half x={x}: {got} != {expected}");
        }
    }
}

#[test]
fn wet_strokes_and_strips_ignore_second_tip_hits_in_their_packet() {
    let extent = [160u32, 64u32];
    let doc = paint_document(extent, "wet-hits");
    let tid = target(&doc);
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 24.0;
    brush.spacing = 0.2;
    brush.wet_mix = layer_core::BrushWetMix { charge_depletion: 0.5, attack: 1.0, ..Default::default() };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    assert!(style.stamp_wet_mix());
    let primaries = wet_stroke_dabs(&brush, tid, 24.0, 140.0, 32.0);
    let mixed: Vec<Dab> = primaries.iter().flat_map(|dab| [*dab, second_hit(dab.center.x + 3.0, dab.center.y + 5.0, 10.0)]).collect();
    let paint = |dabs: &[Dab]| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let batch = make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent);
        submit_settled(&mut r, FramePacket { reset_layers: true, dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) });
        let pixels = canonical_pixels(&mut r);
        let strip = second_tip_strip(&mut r, 1, style.clone(), dabs.iter().map(|dab| Dab { center: Point { x: dab.center.x - 16.0, y: dab.center.y + 32.0 }, ..*dab }).collect());
        (pixels, strip)
    };
    let (canvas, strip) = paint(&primaries);
    assert!(canvas.iter().any(|p| p[3] > 0.1), "wet canvas must paint");
    assert!(strip.iter().any(|&a| a > 25), "wet strip must paint");
    let (mixed_canvas, mixed_strip) = paint(&mixed);
    assert!(mixed_canvas == canvas, "hits must not change wet paint");
    assert!(mixed_strip == strip, "hits must not change a wet strip");
}

#[test]
fn a_turned_square_second_tip_reaches_its_corners() {
    let extent = [128, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let tip = second_tip_image(&mut r, "test:second-square", |_| 255);
    let style = second_tip_style(layer_core::SecondBrushJoin::Multiply, 1.0, tip);
    let turn = std::f32::consts::FRAC_1_SQRT_2;
    let dabs = vec![
        make_dab([64.0, 64.0], 56.0, [0.5, 0.5, 0.5, 1.0], 1.0, 1.0),
        Dab::second_tip(Point { x: 64.0, y: 64.0 }, [20.0, 20.0], [turn, turn], 0, 0.0),
    ];
    let pixels = paint_frames(&mut r, &doc, extent, &style, &[dabs]);
    for (x, y) in [(64, 64), (90, 64), (64, 38), (38, 64), (64, 90)] {
        assert!(pixel_at(&pixels, extent[0], x, y)[3] > 0.95, "corner ({x},{y}) of a turned square hit must count");
    }
    for (x, y) in [(84, 84), (44, 44)] {
        assert_eq!(pixel_at(&pixels, extent[0], x, y)[3], 0.0, "({x},{y}) lies outside the turned square");
    }
}

#[test]
fn a_cold_renderer_prepares_a_never_used_built_in_second_tip_before_the_first_stroke() {
    let extent = [128, 128];
    let doc = doc_with_color(extent, DocumentColor::default());
    let leaf = AssetId::from(layer_core::LEAF_TIP_ASSET);
    let style = second_tip_style(layer_core::SecondBrushJoin::Multiply, 1.0, BrushTip::Mask(leaf.clone()));
    let dabs = vec![make_dab([64.0, 64.0], 40.0, [0.2, 0.4, 0.6, 1.0], 1.0, 1.0), second_hit(64.0, 64.0, 30.0)];
    let mut eager = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let expected = paint_frames(&mut eager, &doc, extent, &style, std::slice::from_ref(&dabs));
    let mut cold = crate::test_support::staged_renderer(&eager, DocumentColor::default());
    let brush = layer_core::default_brush(layer_core::DefaultBrushPreset::ALL[0]);
    cold.prepare_startup(&doc, &brush, false).unwrap();
    crate::test_support::wait_startup(&mut cold, std::time::Instant::now() + std::time::Duration::from_secs(60), |progress| progress.brush_ready, format_args!("startup"));
    assert!(cold.texture_view(&leaf).is_err(), "the leaf is unused before the stroke");
    assert_eq!(paint_frames(&mut cold, &doc, extent, &style, &[dabs]), expected);
}

#[test]
fn ordinary_predicted_flow_stamp_on_layer_mask_matches_settled_display() {
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };
    let extent = [256, 256];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Paint".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color = color;
    let paint_target = doc.working.target.unwrap();

    let (mut p_fill, mut e_fill) = {
        let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
        let (p, c) = input_queue(64);
        (
            p,
            CanvasEngine::new(renderer, doc, c, crate::test_support::view(extent), ViewTransform::IDENTITY)
                .unwrap(),
        )
    };
    let solid = layer_core::BrushSnapshot {
        color_rgba_linear: [0.9, 0.2, 0.15, 1.0],
        diameter: 180.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 1.0,
        spacing: 0.25,
        mappings: std::sync::Arc::from([]),
        grain: None,
        stabilization: layer_core::BrushStabilization { strength: 0.0, ..Default::default() },
        taper: layer_core::BrushTaper { mode: layer_core::TaperMode::Off, ..Default::default() },
        ..layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush)
    };
    e_fill.set_brush(solid).unwrap();
    let mut now = 100_000_000u64;
    for (i, (phase, pos)) in [
        (PenPhase::Down, [128.0, 128.0]),
        (PenPhase::Move, [140.0, 128.0]),
        (PenPhase::Up, [140.0, 128.0]),
    ]
    .into_iter()
    .enumerate()
    {
        p_fill
            .push(PenEvent {
                device_id: 1,
                sequence: i as u64 + 1,
                timestamp_ns: now,
                view_revision: 0,
                surface_position: Point { x: pos[0], y: pos[1] },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        now += 10_000_000;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while std::time::Instant::now() < deadline {
        e_fill.render_frame_at(now).unwrap();
        let _ = e_fill.poll_stamp_publication().unwrap();
        now += 16_000_000;
        if !e_fill.has_active_stroke()
            && !e_fill.has_pending_input()
            && !e_fill.has_pending_document_edits()
            && !e_fill.raster_backing_pending()
            && !e_fill.backend().has_pending_submission()
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(e_fill.document().target_raster(paint_target).unwrap().try_data().is_some());

    let mut masked_doc = e_fill.document().clone();
    let mut mask = layer_core::CoverageSnapshot::reveal_all(
        masked_doc.artwork.coverage.next_handle(),
        extent,
        [0; 2],
    );
    mask.source.default_coverage = 0.0;
    crate::layer_tests::placement::set_mask(&mut masked_doc, mask);
    let mask_target = SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&masked_doc).target);
    masked_doc.working.target = Some(mask_target);

    let renderer = WgpuRasterizer::new_native_headless(color).unwrap();
    let (mut producer, consumer) = input_queue(64);
    let mut engine = CanvasEngine::new(
        renderer,
        masked_doc,
        consumer,
        crate::test_support::view(extent),
        ViewTransform::IDENTITY,
    )
    .unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();
    let flow_mask_brush = layer_core::BrushSnapshot {
        color_rgba_linear: [1.0, 1.0, 1.0, 1.0],
        diameter: 48.0,
        hardness: 1.0,
        opacity: 1.0,
        flow: 0.25,
        spacing: 2.0,
        rendering: layer_core::BrushRendering {
            accumulation: BrushAccumulation::Flow,
            anti_aliasing: true,
            ..Default::default()
        },
        mappings: std::sync::Arc::from([]),
        grain: None,
        stabilization: layer_core::BrushStabilization { strength: 0.0, ..Default::default() },
        taper: layer_core::BrushTaper {
            mode: layer_core::TaperMode::Fixed,
            fixed_widths: [0.0, 40.0],
            ..Default::default()
        },
        ..layer_core::default_brush(layer_core::DefaultBrushPreset::Paintbrush)
    };
    engine.set_brush(flow_mask_brush).unwrap();
    engine.set_live_contact(None);

    let step = |engine: &mut CanvasEngine<WgpuRasterizer>, now: &mut u64, full: bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            engine.render_frame_at(*now).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            *now += 16_000_000;
            let done = if full {
                !engine.has_active_stroke()
                    && !engine.has_pending_input()
                    && !engine.has_pending_document_edits()
                    && !engine.raster_backing_pending()
                    && !engine.backend().has_pending_submission()
            } else {
                !engine.has_pending_input()
                    && !engine.raster_backing_pending()
                    && engine.backend().can_submit()
            };
            if done {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("mask stroke did not settle");
    };

    let mut ts = 100_000_000u64;
    step(&mut engine, &mut ts, true);
    let before_pixels = crate::test_support::canonical_pixels(engine.backend_mut());

    for (seq, (phase, pos)) in [
        (10u64, (PenPhase::Down, [112.0, 128.0])),
        (11u64, (PenPhase::Move, [136.0, 128.0])),
    ] {
        producer
            .push(PenEvent {
                device_id: 1,
                sequence: seq,
                timestamp_ns: ts,
                view_revision: 0,
                surface_position: Point { x: pos[0], y: pos[1] },
                pressure: 1.0,
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        ts += 10_000_000;
    }
    step(&mut engine, &mut ts, false);
    let preview_pixels = crate::test_support::canonical_pixels(engine.backend_mut());
    assert_ne!(preview_pixels, before_pixels, "tapered mask preview must be visible before pen up");

    producer
        .push(PenEvent {
            device_id: 1,
            sequence: 12,
            timestamp_ns: ts,
            view_revision: 0,
            surface_position: Point { x: 136.0, y: 128.0 },
            pressure: 0.0,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            phase: PenPhase::Up,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        })
        .unwrap();
    step(&mut engine, &mut ts, true);
    let settled_pixels = crate::test_support::canonical_pixels(engine.backend_mut());

    let idx = (128 * extent[0] + 112) as usize;
    let preview_px = preview_pixels[idx];
    let settled_px = settled_pixels[idx];
    for c in 0..4 {
        assert!(
            (preview_px[c] - settled_px[c]).abs() <= 0.02,
            "ordinary tapered Flow mask preview at (112,128) channel {c} differs from settled stroke: preview={preview_px:?} settled={settled_px:?}"
        );
    }
}

#[test]
fn wet_stamp_tight_spacing_bounds_wet_work_per_submission_in_strokes_previews_and_undo() {
    use crate::test_support::PassCounts;
    use layer_core::{BrushSnapshot, BrushWetMix, ColorMixSpace};
    use layer_engine::{CanvasEngine, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};

    let extent = [512u32, 256u32];
    let doc = paint_document(extent, "wet-bound-single");
    let tid = target(&doc);
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 64.0;
    brush.spacing = 0.005;
    brush.opacity = 1.0;
    brush.grain = None;
    brush.mappings = Arc::from([]);
    brush.color_rgba_linear = [0.85, 0.25, 0.15, 1.0];
    brush.wet_mix = BrushWetMix {
        dilution: 0.2,
        pull: 0.85,
        blur: 0.02,
        mix_space: ColorMixSpace::Classic,
        ..Default::default()
    };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    assert!(style.stamp_wet_mix() && style.wet_microbatch_k() == 3);

    let count = 300usize;
    let dabs: Vec<Dab> = (0..count)
        .map(|i| {
            let t = i as f32 / (count - 1) as f32;
            let x = 64.0 + 384.0 * t;
            let y = 128.0 + 48.0 * (t * std::f32::consts::TAU).sin();
            let mut dab = make_dab([x, y], 32.0, [0.85, 0.25, 0.15, 1.0], 0.8, 1.0);
            dab.contact = [1.0, 0.0, i as f32 * 1.3, 0.5];
            dab.dilution = brush.wet_mix.dilution;
            dab.material = [0.0, brush.wet_mix.pull, brush.wet_mix.charge, 0.0];
            dab
        })
        .collect();

    let mut r_big = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let batch = make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent);
    let init_packet = FramePacket { reset_layers: true, dabs: &dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) };
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut max_encoders_per_submit = 0u64;
    loop {
        r_big.poll_startup().unwrap();
        let before = PassCounts::snapshot();
        match r_big.submit_when_ready(init_packet, None) {
            std::task::Poll::Ready(Ok(())) => {
                let delta = PassCounts::snapshot().delta(before);
                max_encoders_per_submit = max_encoders_per_submit.max(delta.command_encoders.div_ceil(delta.submissions.max(1)));
                break;
            }
            std::task::Poll::Pending => {
                assert!(Instant::now() < deadline, "oversized wet submit timed out");
                r_big.poll_pending(init_packet.view).unwrap();
                std::thread::sleep(Duration::from_millis(1));
            }
            std::task::Poll::Ready(Err(err)) => panic!("oversized wet submit failed: {err:?}"),
        }
    }
    while r_big.has_pending_submission() || r_big.stamp.merge_pending() {
        assert!(Instant::now() < deadline, "oversized wet settle timed out");
        r_big.wait_idle().unwrap();
        r_big.poll_pending(init_packet.view).unwrap();
    }
    r_big.wait_idle().unwrap();
    assert!(!r_big.stamp.has_active() && !r_big.stamp.merge_pending());
    assert!(max_encoders_per_submit <= 1, "submission rotated command encoders: {max_encoders_per_submit}");
    let big_pixels = canonical_pixels(&mut r_big);
    let before_preview = crate::test_support::wet_microbatches_per_submission().len();
    let preview = BrushStampRequest {
        style: style.clone(),
        dabs: dabs.clone(),
        bounds: layer_core::Rect::around([Point { x: 0.0, y: 0.0 }, Point { x: extent[0] as f32, y: extent[1] as f32 }]),
        shape_strength: None,
        size: extent,
        colored_ground: None,
        pad: false,
    };
    while !r_big.request_brush_stamp(1, &preview).unwrap() {
        assert!(Instant::now() < deadline, "dense wet preview was not accepted");
        std::thread::sleep(Duration::from_millis(1));
    }
    let preview_image = loop {
        if let Some(image) = r_big.take_brush_stamp() {
            break image.unwrap();
        }
        assert!(Instant::now() < deadline, "dense wet preview timed out");
        std::thread::sleep(Duration::from_millis(1));
    };
    assert!(preview_image.bytes.iter().any(|&alpha| alpha > 50), "the dense wet preview must draw ink");
    let preview_work = crate::test_support::wet_microbatches_per_submission().split_off(before_preview);
    assert!(preview_work.len() > 1, "the dense wet preview must split across submissions: {preview_work:?}");

    let mut r_split = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let chunk_size = 15usize;
    for (idx, chunk) in dabs.chunks(chunk_size).enumerate() {
        let first = idx == 0;
        let last = (idx + 1) * chunk_size >= dabs.len();
        let chunk_batch = make_batch(tid, 1, DabBatchKind::Persistent, first, last, 0, chunk.len() as u32, style.clone(), extent);
        submit_settled(
            &mut r_split,
            FramePacket {
                reset_layers: first,
                dabs: chunk,
                dab_batches: &[chunk_batch],
                ..packet(doc.scene(), extent)
            },
        );
    }
    let split_pixels = canonical_pixels(&mut r_split);
    assert!(big_pixels.iter().any(|p| p[3] > 0.2), "wet stroke must draw visible ink");
    let max_diff = big_pixels
        .iter()
        .zip(&split_pixels)
        .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
        .fold(0.0f32, f32::max);
    assert!(max_diff <= 1e-4, "single-turn wet batch diverged from split submission: max_diff={max_diff}");

    let engine_extent = [512u32, 512u32];
    let mut engine_doc = paint_document(engine_extent, "wet-engine-bound-undo");
    engine_doc.working.occurrence = Some(crate::layer_tests::placement::occurrence_id(&engine_doc));
    engine_doc.working.target = Some(target(&engine_doc));
    let renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (mut producer, consumer) = input_queue(256);
    let mut engine = CanvasEngine::new(
        renderer,
        engine_doc,
        consumer,
        crate::test_support::view(engine_extent),
        ViewTransform::IDENTITY,
    )
    .unwrap();
    engine
        .set_brush(BrushSnapshot {
            diameter: 128.0,
            spacing: 0.005,
            shape: layer_core::BrushShape { count: 4, ..brush.shape },
            ..brush
        })
        .unwrap();
    let mut ts = 10_000_000u64;
    let events = 40usize;
    for i in 0..events {
        let t = i as f32 / (events - 1) as f32;
        let phase = if i == 0 {
            PenPhase::Down
        } else if i + 1 == events {
            PenPhase::Up
        } else {
            PenPhase::Move
        };
        producer
            .push(PenEvent {
                device_id: 1,
                sequence: i as u64 + 1,
                timestamp_ns: ts,
                view_revision: 0,
                surface_position: Point { x: 64.0 + 384.0 * t, y: 256.0 + 120.0 * (t * std::f32::consts::TAU).sin() },
                pressure: if phase == PenPhase::Up { 0.0 } else { 0.8 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        ts += 5_000_000;
    }
    let mut engine_max_passes = 0u64;
    let mut engine_max_encoders_per_submit = 0u64;
    let mut rounds = 0usize;
    let engine_deadline = Instant::now() + Duration::from_secs(30);
    while engine.has_active_stroke()
        || engine.has_pending_input()
        || engine.has_pending_document_edits()
        || engine.raster_backing_pending()
        || engine.backend().has_pending_submission()
        || engine.backend().stamp.merge_pending()
        || rounds == 0
    {
        assert!(Instant::now() < engine_deadline, "engine wet stroke did not settle");
        let _ = engine.backend_mut().wait_idle();
        let before = PassCounts::snapshot();
        engine.render_frame_at(ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        let delta = PassCounts::snapshot().delta(before);
        engine_max_passes = engine_max_passes.max(delta.total);
        engine_max_encoders_per_submit =
            engine_max_encoders_per_submit.max(delta.command_encoders.div_ceil(delta.submissions.max(1)));
        ts += 16_000_000;
        rounds += 1;
        if delta.submissions == 0 {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let _ = engine.backend_mut().wait_idle();
    assert!(engine_max_passes <= 24, "engine per-frame pass count exceeded bound: {engine_max_passes}");
    assert!(
        engine_max_encoders_per_submit <= 1,
        "engine submission rotated command encoders: {engine_max_encoders_per_submit}"
    );
    let drawn = canonical_pixels(engine.backend_mut());
    assert!(drawn.iter().any(|p| p[3] > 0.2), "engine wet stroke must draw visible ink");
    assert!(engine.undo().unwrap(), "undo after settled wet stroke must succeed");
    let mut undo_rounds = 0usize;
    while engine.has_pending_document_edits()
        || engine.raster_backing_pending()
        || engine.backend().has_pending_submission()
        || undo_rounds == 0
    {
        assert!(undo_rounds < 64, "undo did not settle");
        let _ = engine.backend_mut().wait_idle();
        engine.render_frame_at(ts).unwrap();
        ts += 16_000_000;
        undo_rounds += 1;
    }
    let _ = engine.backend_mut().wait_idle();
    let undone = canonical_pixels(engine.backend_mut());
    let max_alpha = undone.iter().map(|p| p[3]).fold(0.0f32, f32::max);
    assert!(max_alpha <= 1e-4, "undo must clear the wet stroke, max_alpha={max_alpha}");
}

#[test]
fn wet_stroke_pixels_match_across_frame_cuts_and_remainders() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};

    let extent = [256u32, 256u32];
    let base_source = rgba8_source(extent, |x, y| {
        if x < 128 {
            [30, 80, 210, 255]
        } else {
            [210, 60, 40, (128 + (y / 2)).min(255) as u8]
        }
    });
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 36.0;
    brush.spacing = 0.08;
    brush.opacity = 1.0;
    brush.hardness = 0.85;
    brush.grain = None;
    brush.mappings = Arc::from([]);
    brush.stabilization.strength = 0.0;
    brush.color_rgba_linear = [0.95, 0.85, 0.1, 1.0];
    brush.wet_mix = BrushWetMix {
        dilution: 0.3,
        pull: 0.8,
        blur: 0.15,
        mix_space: ColorMixSpace::Paint,
        ..Default::default()
    };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    assert!(style.stamp_wet_mix() && style.wet_microbatch_k() == 3);

    let make_events = |length: f32| -> Vec<PenEvent> {
        let steps = 12usize;
        (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                let phase = if i == 0 {
                    PenPhase::Down
                } else if i == steps {
                    PenPhase::Up
                } else {
                    PenPhase::Move
                };
                PenEvent {
                    device_id: 1,
                    sequence: i as u64 + 1,
                    timestamp_ns: (i as u64 + 1) * 8_000_000,
                    view_revision: 0,
                    surface_position: Point { x: 40.0 + length * t, y: 128.0 + 18.0 * (t * std::f32::consts::PI).sin() },
                    pressure: if phase == PenPhase::Up { 0.0 } else { 0.85 },
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    phase,
                    tool: ToolKind::Pen,
                    flags: SampleFlags::PRIMARY,
                }
            })
            .collect()
    };

    let count_expanded_dabs = |events: &[PenEvent]| -> usize {
        let mut doc = paint_document(extent, "wet-cut-count");
        let tid = target(&doc);
        doc.working.occurrence = Some(crate::layer_tests::placement::occurrence_id(&doc));
        doc.working.target = Some(tid);
        let pts: Vec<layer_core::StrokePoint> = events
            .iter()
            .filter(|e| e.phase != PenPhase::Up)
            .map(|e| layer_core::StrokePoint {
                position: e.surface_position,
                pressure: e.pressure,
                tilt: [0.0, 0.0],
                twist: 0.0,
                elapsed_micros: (e.timestamp_ns / 1_000) as u32,
            })
            .collect();
        let mut stroke = layer_core::Stroke::new(StrokeId(1), tid, StrokeTool::Brush, brush.clone(), pts).unwrap();
        stroke.pen_up = true;
        let mut raw = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut raw);
        layer_render::stamp_expand_wet_dabs(&style, &raw, &mut None)
            .into_iter()
            .filter_map(|d| layer_render::stamp_wet_valid_dab(&style, d, extent))
            .count()
    };

    let mut by_remainder = [None, None, None];
    for step in 0..40 {
        let len = 120.0 + step as f32 * 0.9;
        let events = make_events(len);
        let n = count_expanded_dabs(&events);
        let rem = n % 3;
        if n > 20 && by_remainder[rem].is_none() {
            by_remainder[rem] = Some((n, events));
        }
        if by_remainder.iter().all(Option::is_some) {
            break;
        }
    }
    assert!(by_remainder.iter().all(Option::is_some), "must find strokes for every remainder mod 3");

    let run_mode = |events: &[PenEvent], mode: usize| -> Vec<[f32; 4]> {
        let mut doc = paint_document(extent, "wet-cut-mode");
        paint_mut(&mut doc).base = Some(PaintBase::new(base_source.clone().into()));
        doc.working.occurrence = Some(crate::layer_tests::placement::occurrence_id(&doc));
        doc.working.target = Some(target(&doc));
        let renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let (mut producer, consumer) = input_queue(128);
        let mut engine = CanvasEngine::new(
            renderer,
            doc,
            consumer,
            crate::test_support::view(extent),
            ViewTransform::IDENTITY,
        )
        .unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
        engine.set_brush(brush.clone()).unwrap();
        let mut ts = 1_000_000u64;
        step_until(&mut engine, &mut ts, |engine| engine.backend().artwork_frame.is_some());

        match mode {
            0 => {
                for &ev in events {
                    producer.push(ev).unwrap();
                }
            }
            1 => {
                for &ev in events {
                    producer.push(ev).unwrap();
                    step_strokes(&mut engine, &mut ts);
                }
            }
            2 => {
                for (i, &ev) in events.iter().enumerate() {
                    producer.push(ev).unwrap();
                    if i == 4 {
                        crate::test_support::evict_published_pages(engine.backend_mut());
                        engine.render_frame_at(ts).unwrap();
                        ts += 16_000_000;
                    } else if i % 2 == 1 {
                        step_strokes(&mut engine, &mut ts);
                    }
                }
            }
            _ => {
                for (i, &ev) in events.iter().enumerate() {
                    producer.push(ev).unwrap();
                    if i == 5 {
                        step_strokes(&mut engine, &mut ts);
                        engine.recover_failed_rasters().unwrap();
                    } else if i % 3 == 2 {
                        step_strokes(&mut engine, &mut ts);
                    }
                }
            }
        }
        settle_strokes(&mut engine, &mut ts);
        assert!(!engine.backend().stamp.has_active() && !engine.backend().stamp.merge_pending());
        canonical_pixels(engine.backend_mut())
    };

    for (rem, entry) in by_remainder.into_iter().enumerate() {
        let (dab_count, events) = entry.unwrap();
        let reference = run_mode(&events, 0);
        for mode in 1..=3 {
            let pixels = run_mode(&events, mode);
            let max_diff = reference
                .iter()
                .zip(&pixels)
                .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
                .fold(0.0f32, f32::max);
            assert!(
                max_diff <= 1e-4,
                "wet stroke remainder {rem} ({dab_count} dabs) mode {mode} diverged: max_diff={max_diff}"
            );
        }
    }
}

#[test]
fn wet_stroke_undo_cancel_and_immediate_new_stroke_leave_nothing_in_renderer() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};

    let extent = [256u32, 256u32];
    let base_source = rgba8_source(extent, |x, _| if x < 128 { [40, 100, 200, 255] } else { [200, 180, 50, 255] });
    let mut doc = paint_document(extent, "wet-lifecycle");
    paint_mut(&mut doc).base = Some(PaintBase::new(base_source.into()));
    doc.working.occurrence = Some(crate::layer_tests::placement::occurrence_id(&doc));
    doc.working.target = Some(target(&doc));
    let renderer = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (mut producer, consumer) = input_queue(256);
    let mut engine = CanvasEngine::new(
        renderer,
        doc,
        consumer,
        crate::test_support::view(extent),
        ViewTransform::IDENTITY,
    )
    .unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    let mut brush = default_brush(DefaultBrushPreset::OpaqueGouache);
    brush.diameter = 40.0;
    brush.wet_mix.blur = 0.1;
    brush.stabilization.strength = 0.0;
    brush.color_rgba_linear = [0.9, 0.1, 0.1, 1.0];
    engine.set_brush(brush.clone()).unwrap();

    let mut ts = 1_000_000u64;
    let mut seq = 1u64;
    let max_diff = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        a.iter()
            .zip(b)
            .flat_map(|(x, y)| (0..4).map(move |c| (x[c] - y[c]).abs()))
            .fold(0.0f32, f32::max)
    };
    let mut push_ev = |producer: &mut layer_engine::InputProducer<PenEvent>, phase: PenPhase, x: f32, y: f32, ts: &mut u64| {
        producer
            .push(PenEvent {
                device_id: 1,
                sequence: seq,
                timestamp_ns: *ts,
                view_revision: 0,
                surface_position: Point { x, y },
                pressure: if matches!(phase, PenPhase::Up | PenPhase::Cancel) { 0.0 } else { 0.85 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                phase,
                tool: ToolKind::Pen,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        seq += 1;
        *ts += 8_000_000;
    };

    settle_strokes(&mut engine, &mut ts);
    let base_pixels = canonical_pixels(engine.backend_mut());

    push_ev(&mut producer, PenPhase::Down, 40.0, 64.0, &mut ts);
    for i in 1..=6 {
        push_ev(&mut producer, PenPhase::Move, 40.0 + i as f32 * 25.0, 64.0, &mut ts);
    }
    step_until(&mut engine, &mut ts, |engine| engine.backend().stamp.has_active());

    push_ev(&mut producer, PenPhase::Cancel, 190.0, 64.0, &mut ts);
    settle_strokes(&mut engine, &mut ts);
    assert!(!engine.has_active_stroke() && !engine.backend().stamp.has_active() && !engine.backend().stamp.merge_pending());
    let after_cancel = canonical_pixels(engine.backend_mut());
    assert!(max_diff(&base_pixels, &after_cancel) <= 1e-4, "cancel must restore base pixels");

    push_ev(&mut producer, PenPhase::Down, 40.0, 80.0, &mut ts);
    for i in 1..=6 {
        push_ev(&mut producer, PenPhase::Move, 40.0 + i as f32 * 26.0, 80.0, &mut ts);
    }
    push_ev(&mut producer, PenPhase::Up, 196.0, 80.0, &mut ts);

    push_ev(&mut producer, PenPhase::Down, 40.0, 180.0, &mut ts);
    for i in 1..=6 {
        push_ev(&mut producer, PenPhase::Move, 40.0 + i as f32 * 26.0, 180.0, &mut ts);
    }
    push_ev(&mut producer, PenPhase::Up, 196.0, 180.0, &mut ts);
    settle_strokes(&mut engine, &mut ts);
    assert_eq!(engine.metrics().committed_strokes, 2);
    assert!(!engine.has_active_stroke() && !engine.backend().stamp.has_active() && !engine.backend().stamp.merge_pending());
    let after_two = canonical_pixels(engine.backend_mut());
    let row_diff = |a: &[[f32; 4]], b: &[[f32; 4]], y: usize| -> f32 {
        (40..200)
            .map(|x| {
                let idx = y * extent[0] as usize + x;
                (0..4).map(|c| (a[idx][c] - b[idx][c]).abs()).fold(0.0f32, f32::max)
            })
            .fold(0.0f32, f32::max)
    };
    assert!(row_diff(&base_pixels, &after_two, 80) > 0.2, "first stroke must paint row 80");
    assert!(row_diff(&base_pixels, &after_two, 180) > 0.2, "immediate second stroke must paint row 180");

    assert!(engine.undo().unwrap());
    settle_strokes(&mut engine, &mut ts);
    assert!(!engine.backend().stamp.has_active() && !engine.backend().stamp.merge_pending());
    let after_undo1 = canonical_pixels(engine.backend_mut());
    assert!(row_diff(&base_pixels, &after_undo1, 80) > 0.2, "first stroke must survive undo of second");
    assert!(row_diff(&base_pixels, &after_undo1, 180) <= 1e-4, "second stroke must be undone cleanly");

    assert!(engine.undo().unwrap());
    settle_strokes(&mut engine, &mut ts);
    assert!(!engine.backend().stamp.has_active() && !engine.backend().stamp.merge_pending());
    let after_undo2 = canonical_pixels(engine.backend_mut());
    assert!(max_diff(&base_pixels, &after_undo2) <= 1e-4, "second undo must restore original base");
}

#[test]
fn stamp_resolve_keeps_full_size_and_reduced_pixels_on_separate_paths() {
    let (_, main) = include_str!("resolve.wgsl").split_once("\nfn main(").unwrap();
    let (full_size, reduced) = main.split_once("if reduce_shift == 0u {").unwrap();
    assert!(!full_size.contains("resolve_pixel("));
    let (full_size, reduced) = reduced.split_once("\n    }\n").unwrap();
    assert_eq!([full_size, reduced].map(|path| path.matches("resolve_pixel(").count()), [1, 1]);
    assert!(!reduced.contains("reduce_shift == 0u"));
}

#[test]
fn stamp_grain_samples_take_their_lod_from_uniform_or_dab_data() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/stamp");
    let mut samples = 0;
    for path in std::fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path()) {
        let name = path.file_name().unwrap().to_str().unwrap();
        if !(name.ends_with(".wgsl") || name == "pipelines.rs") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        assert!(!source.contains("textureDimensions(grain_tex"), "{name} sizes the grain texture in the kernel");
        for (at, _) in source.match_indices("textureSampleLevel(grain_tex, grain_sampler, uv, ") {
            samples += 1;
            let lod = source[at..].split_once(", uv, ").unwrap().1.split_once(')').unwrap().0;
            let function = &source[source[..at].rfind("\nfn ").unwrap()..at];
            let parameter = function.split_once('{').unwrap().0.contains(&format!("{lod}: f32"));
            assert!(
                lod.contains('.') || (parameter && !function.contains(&format!("let {lod}"))),
                "{name} computes the grain LOD {lod} in the kernel"
            );
        }
    }
    assert!(samples >= 5, "found {samples} grain samples");
}

#[test]
fn moving_grain_lods_follow_each_dab_grain_transform() {
    let shader_rule = |xform: [f32; 4], dims: [u32; 2], step: [f32; 2]| {
        let rate = ((xform[0] * step[0]).hypot(xform[1] * step[1]) * dims[0] as f32)
            .max((xform[2] * step[0]).hypot(xform[3] * step[1]) * dims[1] as f32);
        rate.max(1.0).log2().max(0.0)
    };
    let moriarty = [1.0 / 4268.88, 0.0, 0.0, 1.0 / 4268.88];
    assert_eq!(moving_grain_lod(moriarty, [4096, 4096], [1.0, 1.0]), 0.0);
    let fine = [1.0 / 1000.0, 0.0, 0.0, 1.0 / 1000.0];
    assert!((moving_grain_lod(fine, [4096, 4096], [1.0, 1.0]) - 4.096f32.log2()).abs() < 1e-6);
    let turned = [0.0021, -0.0013, 0.0008, 0.0034];
    for (dims, step) in [([4096, 1024], [1.0, 1.0]), ([512, 2048], [3.5, 0.75]), ([1, 1], [1.0, 1.0])] {
        assert!((moving_grain_lod(turned, dims, step) - shader_rule(turned, dims, step)).abs() < 1e-6);
    }

    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.grain = Some(BrushGrain {
        depth: 0.75,
        texture: Some(AssetId::from("test:moving-grain-lod")),
        placement: GrainPlacement::Moving,
        scale: 0.05,
        scale_with_size: 1.0,
        rotate_with_stroke: 1.0,
        tilt_size_compression: true,
        ..Default::default()
    });
    let dabs: Vec<Dab> = [(24.0, 0.0, 0.6), (96.0, 0.7, -0.4), (200.0, 0.3, 1.1)]
        .into_iter()
        .enumerate()
        .map(|(i, (size, tilt, angle))| {
            let mut dab = make_dab([64.0 + 80.0 * i as f32, 128.0], size, [0.8, 0.3, 0.1, 1.0], 0.7, 0.4);
            dab.material[0] = 0.75;
            dab.contact[1] = tilt;
            dab.previous_contact = [0.0, 0.0, angle, 48.0];
            dab
        })
        .collect();
    let (grain_tile, grain_axes, _) =
        stroke_grain_transform(&style, paper::Grain::FLAT, [2048, 512], None);
    let binned = bin_dabs(
        &style,
        &dabs,
        [512, 256],
        TipMetrics { side: 1, coverage: &[1.0], ..Default::default() },
        RgbSpace::Srgb,
        StorageMode::ColorHdr16,
        1.0,
        grain_tile,
        grain_axes,
        [2048, 512],
        None,
    );
    assert!(binned.moving_grain && binned.extras.len() == dabs.len());
    let lods: Vec<f32> = binned.extras.iter().map(|extra| extra.fade_grain_lod[2]).collect();
    for (extra, lod) in binned.extras.iter().zip(&lods) {
        assert!((lod - shader_rule(extra.grain_xform, [2048, 512], [1.0, 1.0])).abs() < 1e-6);
    }
    assert!(lods.iter().all(|&lod| lod > 0.0) && lods[0] > lods[2], "{lods:?}");
}

#[test]
fn direct_feedback_seeds_backdrop_honors_lock_selection_and_separate_fixed_grain() {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let make_direct = || {
        let mut b = layer_core::BrushSnapshot {
            curve_evaluator: layer_core::CurveEvaluator::NaturalTable,
            options: Some(Arc::new(layer_core::BrushOptions {
                recursive_mixing: true, spacing_caps_size: true, ..Default::default()
            })),
            ..Default::default()
        };
        b.stabilization.filter = layer_core::InputFilter::Ordered;
        b.rendering.accumulation = BrushAccumulation::Gradual;
        b.rendering.blend_mode = BrushBlendMode::Normal;
        b.opacity = 1.0;
        let mut s = DabStyle::for_brush(&b, StrokeTool::Brush);
        s.blend_space = BlendSpace::Linear;
        s
    };
    let run = |style: DabStyle, grain_asset: Option<(&AssetId, &[u8])>| -> Vec<[f32; 4]> {
        let doc = doc_with_color(extent, color);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        if let Some((id, bytes)) = grain_asset {
            r.prepare_asset(id, HostImage { width: 16, height: 16, stride: 16, format: PixelFormat::R8Unorm, bytes }).unwrap();
        }
        let id = target(&doc);
        let base_dab = make_dab([32.5; 2], 16.0, [0.0, 0.0, 1.0, 1.0], 0.25, 1.0);
        let base_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        submit_settled(&mut r, FramePacket {
            dabs: &[base_dab],
            dab_batches: &[make_batch(id, 1, DabBatchKind::Persistent, true, true, 0, 1, base_style, extent)],
            ..packet(doc.scene(), extent)
        });
        let hit = make_dab([32.5; 2], 6.0, [1.0; 4], 0.5, 1.0);
        submit_settled(&mut r, FramePacket {
            dabs: &[hit],
            dab_batches: &[make_batch(id, 2, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        });
        canonical_pixels(&mut r)
    };
    let unlocked = run(make_direct(), None);
    let c = pixel_at(&unlocked, 64, 32, 32);
    let untouched = pixel_at(&unlocked, 64, 22, 32);
    assert!((c[0] - 0.5).abs() < 0.01 && (c[2] - 0.6255).abs() < 0.01 && (c[3] - 0.6255).abs() < 0.01, "{c:?}");
    assert!((untouched[2] - 0.25).abs() < 1e-5 && (untouched[3] - 0.25).abs() < 1e-5, "{untouched:?}");

    let mut locked_style = make_direct();
    locked_style.alpha_locked = true;
    let locked = run(locked_style, None);
    let lc = pixel_at(&locked, 64, 32, 32);
    assert!((lc[3] - 64.0 / 255.0).abs() < 0.006 && (lc[0] - 0.2007).abs() < 0.01, "{lc:?}");

    let mut sel_bytes = vec![0u8; 64 * 64];
    for y in 0..64 {
        for x in 0..33 { sel_bytes[y * 64 + x] = 128; }
    }
    let words: Vec<u32> = sel_bytes.as_chunks::<4>().0.iter().map(|&c| u32::from_le_bytes(c)).collect();
    let mask = layer_core::SelectionPixels::bytes([64, 64], [0, 0, 64, 64], words).unwrap();
    let mut sel_style = make_direct();
    sel_style.selection = Some(Arc::new(Selection::pixels(Arc::new(mask))));
    let selected = run(sel_style, None);
    let sc = pixel_at(&selected, 64, 32, 32);
    let outside = pixel_at(&selected, 64, 33, 32);
    assert!((sc[0] - 0.251).abs() < 0.01 && (sc[3] - 0.438).abs() < 0.01, "{sc:?}");
    assert!((outside[0]).abs() < 1e-5 && (outside[2] - 0.25).abs() < 1e-5 && (outside[3] - 0.25).abs() < 1e-5, "{outside:?}");

    let gid = AssetId::from("test:c1-sep-grain");
    let gbytes = vec![128u8; 16 * 16];
    let mut sep_style = make_direct();
    sep_style.grain = Some(layer_core::BrushGrain {
        texture: Some(gid.clone()),
        depth: 1.0,
        placement: layer_core::GrainPlacement::PerStroke,
        mode: layer_core::GrainBlendMode::Multiply,
        ..Default::default()
    });
    let sep = run(sep_style, Some((&gid, &gbytes)));
    let fc = pixel_at(&sep, 64, 32, 32);
    let fu = pixel_at(&sep, 64, 22, 32);
    assert!((fc[0] - 0.251).abs() < 0.01 && (fc[3] - 0.438).abs() < 0.01, "{fc:?}");
    assert!((fu[2] - 0.25).abs() < 1e-5 && (fu[3] - 0.25).abs() < 1e-5, "{fu:?}");
}

#[test]
fn ordered_modes_gamma_burn_and_separate_direct_edges() {
    let extent = [64, 64];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let one = |w: f32, rgb: [f32; 3]| make_dab([32.5; 2], 16.0, [rgb[0], rgb[1], rgb[2], 1.0], w, 1.0);
    let run = |mut style: DabStyle, back: Option<Dab>, paint: Dab, grain: Option<(&AssetId, &[u8])>| -> [f32; 4] {
        let doc = doc_with_color(extent, color);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        if let Some((id, bytes)) = grain {
            r.prepare_asset(id, HostImage { width: 16, height: 16, stride: 16, format: PixelFormat::R8Unorm, bytes }).unwrap();
        }
        style.blend_space = BlendSpace::Linear;
        let id = target(&doc);
        if let Some(bg) = back {
            let bs = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            submit_settled(&mut r, FramePacket {
                dabs: &[bg], dab_batches: &[make_batch(id, 1, DabBatchKind::Persistent, true, true, 0, 1, bs, extent)],
                ..packet(doc.scene(), extent)
            });
        }
        submit_settled(&mut r, FramePacket {
            dabs: &[paint], dab_batches: &[make_batch(id, 2, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
            ..packet(doc.scene(), extent)
        });
        pixel_at(&canonical_pixels(&mut r), 64, 32, 32)
    };
    let near = |a: [f32; 4], b: [f32; 4], tol: f32| {
        for (x, y) in a.into_iter().zip(b) {
            assert!((x - y).abs() < tol, "{a:?} vs {b:?}");
        }
    };
    let ord = |acc: BrushAccumulation, recursive: bool| {
        let mut b = layer_core::BrushSnapshot {
            curve_evaluator: layer_core::CurveEvaluator::NaturalTable,
            options: Some(Arc::new(layer_core::BrushOptions {
                recursive_mixing: recursive, spacing_caps_size: true, ..Default::default()
            })),
            ..Default::default()
        };
        b.stabilization.filter = layer_core::InputFilter::Ordered;
        b.rendering.accumulation = acc;
        b.opacity = 1.0;
        DabStyle::for_brush(&b, StrokeTool::Brush)
    };

    let mut shade = ord(BrushAccumulation::Flow, false);
    shade.rendering.blend_mode = BrushBlendMode::Shade;
    near(run(shade.clone(), Some(one(0.5, [0.4, 0.8, 0.2])), one(0.5, [0.0, 1.0, 0.0]), None), [0.1, 0.4, 0.05, 0.5], 0.002);
    near(run(shade.clone(), None, one(0.5, [1.0; 3]), None), [0.0; 4], 0.002);

    let mut darker = ord(BrushAccumulation::Flow, false);
    darker.rendering.blend_mode = BrushBlendMode::DarkerColor;
    near(run(darker, Some(one(1.0, [0.0, 0.5, 0.0])), one(1.0, [1.0, 0.0, 0.0]), None), [0.0, 0.5, 0.0, 1.0], 0.002);
    let mut lighter = ord(BrushAccumulation::Flow, false);
    lighter.rendering.blend_mode = BrushBlendMode::LighterColor;
    near(run(lighter, Some(one(1.0, [0.0, 0.5, 0.0])), one(1.0, [1.0, 0.0, 0.0]), None), [1.0, 0.0, 0.0, 1.0], 0.002);

    let mut gamma = ord(BrushAccumulation::Flow, false);
    gamma.gamma_blend = true;
    near(run(gamma.clone(), Some(one(1.0, [1.0, 0.0, 0.0])), one(0.5, [0.0, 1.0, 0.0]), None), [0.5_f32.sqrt(), 0.5_f32.sqrt(), 0.0, 1.0], 0.002);
    let mut gamma_behind = gamma.clone();
    gamma_behind.rendering.blend_mode = BrushBlendMode::Behind;
    near(run(gamma_behind, Some(one(0.5, [0.0, 0.0, 1.0])), one(0.5, [1.0, 0.0, 0.0]), None), [0.25, 0.0, 0.5, 0.75], 0.002);

    let mut iso_burn = ord(BrushAccumulation::Flow, false);
    iso_burn.rendering.burnt_edge = 1.0;
    near(run(iso_burn.clone(), Some(one(1.0, [0.75; 3])), one(0.5, [0.5; 3]), None), [0.546875, 0.546875, 0.546875, 1.0], 0.002);
    iso_burn.burnt_edge_blend = BrushBlendMode::Screen;
    near(run(iso_burn, Some(one(1.0, [0.75; 3])), one(0.5, [0.5; 3]), None), [0.765625, 0.765625, 0.765625, 1.0], 0.002);

    let mut sep_pool = ord(BrushAccumulation::Gradual, true);
    sep_pool.rendering.wet_edge = 1.0;
    let pooled = 1.0 - (2.25_f32.sin() / 2.25_f32).abs();
    near(run(sep_pool, None, one(0.5, [1.0; 3]), None), [pooled; 4], 0.006);

    let mut sep_burn = ord(BrushAccumulation::Gradual, true);
    sep_burn.rendering.burnt_edge = 1.0;
    near(run(sep_burn.clone(), Some(one(1.0, [1.0, 0.0, 0.0])), one(0.5, [1.0; 3]), None), [1.0, 0.25, 0.25, 1.0], 0.006);
    sep_burn.burnt_edge_blend = BrushBlendMode::Screen;
    near(run(sep_burn, Some(one(1.0, [1.0, 0.0, 0.0])), one(0.5, [1.0; 3]), None), [1.0, 0.5, 0.5, 1.0], 0.006);

    let gid = AssetId::from("test:c2-sep-edge-grain");
    let gbytes = vec![128u8; 16 * 16];
    let mut sep_all = ord(BrushAccumulation::Gradual, true);
    sep_all.rendering.wet_edge = 1.0;
    sep_all.rendering.burnt_edge = 1.0;
    sep_all.grain = Some(layer_core::BrushGrain {
        texture: Some(gid.clone()), depth: 1.0, placement: layer_core::GrainPlacement::PerStroke,
        mode: layer_core::GrainBlendMode::Multiply, ..Default::default()
    });
    let a = pooled * (128.0 / 255.0);
    let g_exp = (1.0 - (0.5 - a).abs()) * a;
    near(run(sep_all, Some(one(1.0, [1.0, 0.0, 0.0])), one(0.5, [1.0; 3]), Some((&gid, &gbytes))), [1.0, g_exp, g_exp, 1.0], 0.006);
}

#[test]
fn ordered_fast_resolve_gates_match_semantics() {
    let doc_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let base = || {
        let mut s = ordered_tip::ordered(BrushAccumulation::Flow);
        s.rendering.blend_mode = BrushBlendMode::Normal;
        s.rendering.alpha_cutoff_mode = layer_core::AlphaCutoffMode::Smooth;
        s.rendering.alpha_threshold = 0.0;
        s.rendering.wet_edge = 0.0;
        s.rendering.burnt_edge = 0.0;
        s.grain = None;
        s
    };
    let fast = |s: &DabStyle, has_base: Option<bool>| {
        let code = resolve_blend_code(s, doc_color);
        is_fast_resolve_style(s, false, doc_color, false, has_base, code)
    };
    assert!(fast(&base(), Some(true)));
    assert!(fast(&base(), Some(false)));
    let mut erase = base();
    erase.mode = DabMode::Erase;
    assert!(fast(&erase, Some(true)));
    assert!(!fast(&erase, Some(false)));

    let mut gamma = base();
    gamma.gamma_blend = true;
    assert!(!fast(&gamma, Some(true)));
    assert!(!fast(&gamma, Some(false)));

    let mut wet = base();
    wet.rendering.wet_edge = 0.25;
    assert!(!fast(&wet, Some(true)));

    let mut burnt = base();
    burnt.rendering.burnt_edge = 0.25;
    assert!(!fast(&burnt, Some(true)));

    let mut hard_zero = base();
    hard_zero.rendering.alpha_cutoff_mode = layer_core::AlphaCutoffMode::Hard;
    hard_zero.rendering.alpha_threshold = 0.0;
    assert!(!fast(&hard_zero, Some(true)));

    for mode in [BrushBlendMode::Shade, BrushBlendMode::Multiply, BrushBlendMode::Behind] {
        let mut s = base();
        s.rendering.blend_mode = mode;
        assert!(!fast(&s, Some(true)), "{mode:?} with base");
        assert!(!fast(&s, Some(false)), "{mode:?} on clear");
    }

    let mut direct = base();
    direct.rendering.accumulation = BrushAccumulation::Gradual;
    direct.recursive_mixing = true;
    assert!(!fast(&direct, Some(true)));

    let mut wet_mix = base();
    wet_mix.wet_mix.dilution = 0.5;
    assert!(!fast(&wet_mix, Some(true)));
}

#[test]
fn packed_feedback_prepares_both_outputs_and_admits_one_large_preview() {
    let extent = [1024, 1024];
    let color = DocumentColor::default();
    let doc = doc_with_color(extent, color);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    r.document_extent = extent;
    let mut style = ordered_tip::ordered(BrushAccumulation::Gradual);
    style.recursive_mixing = true;
    let packed = accum_variants(&style, false);
    let mut edge = style.clone();
    edge.rendering.wet_edge = 0.5;
    let separate = accum_variants(&edge, false);
    let f32_mode = StorageMode::ColorF32;
    let p = &r.pipelines.stamp;
    for (set, plain, edges) in [(packed, true, false), (separate, false, true), (packed | separate, true, true)] {
        for half in [false, true] {
            for (route, want) in [
                (pipelines::ResolveRoute::Plain, false),
                (pipelines::ResolveRoute::OrderedPacked, plain),
                (pipelines::ResolveRoute::OrderedDirect, edges),
                (pipelines::ResolveRoute::OrderedSeparate, false),
            ] {
                let id = p.color_resolve(f32_mode, half, route).identity();
                assert_eq!(p.mode_pipelines(f32_mode, set, true, false).any(|v| v.identity() == id), want);
            }
        }
    }
    pollster::block_on(r.compilation.prepare_all(p.mode_pipelines(f32_mode, packed, true, false).chain([&p.copy_slots]))).unwrap();
    let dab = make_dab([512.; 2], 306., [1.; 4], 1., 0.75);
    let view = packet(doc.scene(), extent).view;
    let mut batch = make_batch(target(&doc), 1, DabBatchKind::Preview, true, false, 0, 1, style, extent);
    assert_eq!(r.preflight_stamp_preview(&batch, &[dab], view), StampPreviewPreflight::Ready);
    batch.dab_count = 2;
    assert_eq!(r.preflight_stamp_preview(&batch, &[dab; 2], view), StampPreviewPreflight::Refused);
}

#[test]
fn ordered_scalar_max_omits_only_empty_corners_at_native_and_preview_scale() {
    let style = ordered_tip::ordered(BrushAccumulation::Max);
    let mut dab = make_dab([1024.; 2], 512., [1.; 4], 1., 0.75);
    dab.rotation = [0.48, 0.64];
    for shift in [0, 1] {
        let b = bin_dabs_shifted(&style, &[dab], [2048 >> shift; 2], TipMetrics { side: 1, coverage: &[1.], ..Default::default() },
            RgbSpace::Srgb, StorageMode::Scalar, 0., [0.; 4], [0.; 4], [1; 2], None, shift, None, 0, None, None);
        let g = layer_render::ordered_dab_geom(&dab, &style, shift);
        let center = 1024 >> shift;
        let radius = g.r / g.cos.hypot(g.sin);
        let span = (radius / SLOT_SIDE as f32).ceil() as u32;
        assert!(!b.touched_slots.contains(&[center / SLOT_SIDE - span; 2]));
        for degree in 0..360 {
            let (s, c) = (degree as f32).to_radians().sin_cos();
            let slot = [c, s].map(|x| (center as f32 + radius * x) as u32 / SLOT_SIDE);
            assert!(b.touched_slots.contains(&slot), "dropped {slot:?} at shift {shift}");
        }
    }
}

#[test]
fn ordered_styles_never_require_general_resolve() {
    use std::collections::HashSet;
    let r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let p = &r.pipelines.stamp;
    let grain = |placement| Some(BrushGrain {
        placement,
        depth: 0.8,
        scale: 1.0,
        mode: GrainBlendMode::Multiply,
        texture: Some(AssetId::from("test:grain")),
        ..Default::default()
    });
    let general_ids: HashSet<usize> = pipelines::SECOND_MODES
        .into_iter()
        .enumerate()
        .flat_map(|(i, m)| [
            p.resolve[m.index()].identity(),
            p.resolve_half[m.index()].identity(),
            p.resolve_plain_edged[0][i].identity(),
            p.resolve_plain_edged[1][i].identity(),
        ])
        .collect();
    let mut checked = 0usize;
    for acc in [BrushAccumulation::Flow, BrushAccumulation::Max, BrushAccumulation::Capped, BrushAccumulation::Gradual] {
        for recursive_mixing in [false, true] {
            for gamma_blend in [false, true] {
                for (wet_edge, burnt_edge) in [(0.0, 0.0), (0.4, 0.0), (0.0, 0.4), (0.3, 0.3)] {
                    for g in [None, grain(GrainPlacement::Moving), grain(GrainPlacement::PerStroke)] {
                        for cutoff in [layer_core::AlphaCutoffMode::Smooth, layer_core::AlphaCutoffMode::Hard] {
                            for blend_mode in [
                                BrushBlendMode::Normal, BrushBlendMode::Multiply,
                                BrushBlendMode::Behind, BrushBlendMode::Overlay,
                                BrushBlendMode::ColorBurn, BrushBlendMode::Shade,
                            ] {
                                for mode in [DabMode::Paint, DabMode::Erase] {
                                    let mut style = ordered_tip::ordered(acc);
                                    style.mode = mode;
                                    style.recursive_mixing = recursive_mixing;
                                    style.gamma_blend = gamma_blend;
                                    style.rendering.wet_edge = wet_edge;
                                    style.rendering.burnt_edge = burnt_edge;
                                    style.rendering.alpha_cutoff_mode = cutoff;
                                    style.rendering.blend_mode = blend_mode;
                                    style.grain = g.clone();
                                    for is_mask in [false, true] {
                                        let variants = accum_variants(&style, is_mask);
                                        for depth in [SampleDepth::U8, SampleDepth::F32] {
                                            let base_mode = binning::style_storage(&style, is_mask, RgbSpace::Srgb, depth);
                                            let mut modes = vec![base_mode, StorageMode::ColorF32];
                                            if !is_mask && mode == DabMode::Paint && !style.stamp_direct_feedback(false) {
                                                modes.push(StorageMode::ColorSdr);
                                                modes.push(StorageMode::ColorHdr16);
                                            }
                                            for m in modes {
                                                let prepared: HashSet<usize> = p
                                                    .mode_pipelines(m, variants, true, is_mask)
                                                    .map(crate::Deferred::identity)
                                                    .collect();
                                                for id in &prepared {
                                                    assert!(
                                                        !general_ids.contains(id),
                                                        "ordered style required general resolve: acc={acc:?} rec={recursive_mixing} gamma={gamma_blend} edges=({wet_edge},{burnt_edge}) cutoff={cutoff:?} blend={blend_mode:?} mode={mode:?} mask={is_mask} storage={m:?}"
                                                    );
                                                }
                                                let route = style_resolve_route(&style, is_mask);
                                                if !matches!(route, pipelines::ResolveRoute::OrderedPacked | pipelines::ResolveRoute::OrderedDirect) || m == StorageMode::ColorF32 {
                                                    for half in [false, true] {
                                                        assert!(prepared.contains(&p.color_resolve(m, half, route).identity()));
                                                    }
                                                }
                                                if matches!(m, StorageMode::Scalar | StorageMode::ColorSdr) {
                                                    let doc_color = DocumentColor { space: RgbSpace::Srgb, depth };
                                                    let code = resolve_blend_code(&style, doc_color);
                                                    let per_stroke = style.grain.as_ref().is_some_and(|g| g.placement == GrainPlacement::PerStroke);
                                                    let fast = is_fast_resolve_style(&style, is_mask, doc_color, per_stroke, Some(true), code);
                                                    if fast {
                                                        for half in [false, true] {
                                                            assert!(prepared.contains(&p.color_resolve(m, half, pipelines::ResolveRoute::Fast).identity()));
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                        let mut needs = crate::compile::Needs::default();
                                        needs.stroke(&r, &style, crate::dry_material::Reach::of_dabs(&[]), is_mask, true);
                                        assert!(
                                            needs.compute.iter().all(|pipe| !general_ids.contains(&pipe.identity())),
                                            "startup stroke needs required general resolve for ordered style"
                                        );
                                        checked += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(checked > 1000);
    let mut control = ordered_tip::ordered(BrushAccumulation::Flow);
    control.ordered_stamp = false;
    let control_variants = accum_variants(&control, false);
    let control_ids: HashSet<usize> = p.mode_pipelines(StorageMode::Scalar, control_variants, true, false)
        .map(crate::Deferred::identity)
        .collect();
    assert!(control_ids.contains(&p.resolve[StorageMode::Scalar.index()].identity()));
    assert!(control_ids.contains(&p.resolve_half[StorageMode::Scalar.index()].identity()));
}

#[test]
fn wet_strokes_prepare_only_the_wet_resolve() {
    let mut style = layer_render::DabStyle::for_brush(&layer_core::default_brush(layer_core::DefaultBrushPreset::HogFlat), StrokeTool::Brush);
    for (depth, mode) in [(SampleDepth::U8, StorageMode::ColorHdr16), (SampleDepth::F32, StorageMode::ColorF32)] {
        let r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth }).unwrap();
        let p = &r.pipelines.stamp;
        for (ordered, wet_edge) in [(false, 0.0), (true, 0.0), (false, 0.5), (true, 0.5)] {
            style.ordered_stamp = ordered;
            style.rendering.wet_edge = wet_edge;
            assert!(style.stamp_wet_mix() && binning::style_storage(&style, false, RgbSpace::Srgb, depth) == mode);
            let mut needs = crate::compile::Needs::default();
            needs.stroke(&r, &style, crate::dry_material::Reach::of_dabs(&[]), false, true);
            let has = |route, half| needs.compute.iter().any(|k| k.identity() == p.color_resolve(mode, half, route).identity());
            let want_edged = wet_edge > 0.0;
            for half in [false, true] {
                let want_half = !half || depth == SampleDepth::U8;
                assert_eq!(has(pipelines::ResolveRoute::Wet, half), want_half && !want_edged);
                assert_eq!(has(pipelines::ResolveRoute::WetEdged, half), want_half && want_edged);
                assert!(!has(pipelines::ResolveRoute::Plain, half) && !has(pipelines::ResolveRoute::PlainEdged, half) && !has(pipelines::ResolveRoute::OrderedSeparate, half));
            }
        }
    }
    let r = WgpuRasterizer::new_native_headless(DocumentColor::default()).unwrap();
    let p = &r.pipelines.stamp;
    let mut plain = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    for (wet_edge, want_route, avoid_route) in [
        (0.0, pipelines::ResolveRoute::Plain, pipelines::ResolveRoute::PlainEdged),
        (0.5, pipelines::ResolveRoute::PlainEdged, pipelines::ResolveRoute::Plain),
    ] {
        plain.rendering.wet_edge = wet_edge;
        let mut needs = crate::compile::Needs::default();
        needs.stroke(&r, &plain, crate::dry_material::Reach::of_dabs(&[]), false, true);
        let has = |route, half| needs.compute.iter().any(|k| k.identity() == p.color_resolve(StorageMode::Scalar, half, route).identity());
        for half in [false, true] {
            assert!(has(want_route, half));
            assert!(!has(avoid_route, half));
        }
    }
}

#[test]
fn tip_bounds_culls_empty_tiles_for_wet_and_dry_image_tips() {
    use layer_render::TipBounds;

    let mut strip = vec![0u8; 512 * 512];
    for y in 119..410 {
        for x in 4..507 {
            strip[y * 512 + x] = 200;
        }
    }
    let oil_bounds = TipBounds::of_bytes(&strip, 512, 512);
    assert_eq!(oil_bounds, TipBounds { extent: [512, 512], min: [4, 119], max: [507, 410] });
    let knife_bounds = TipBounds { extent: [512, 512], min: [13, 120], max: [499, 392] };

    let mut rim = vec![0u8; 512 * 512];
    rim[256 * 512] = 1;
    let rim_bounds = TipBounds::of_bytes(&rim, 512, 512);
    assert_eq!(rim_bounds, TipBounds { extent: [512, 512], min: [0, 256], max: [1, 257] });
    let rim_rect = rim_bounds.local_rect(0.0).unwrap();
    assert_eq!(rim_rect[0], -1.0);
    assert!(rim_rect[2] < -0.98);

    let zero_bounds = TipBounds::of_bytes(&vec![0u8; 64 * 64], 64, 64);
    assert_eq!(zero_bounds.local_rect(0.0), None);
    assert_eq!(zero_bounds.local_rect(-1.0), Some([-1.0, -1.0, 1.0, 1.0]));
    assert_eq!(oil_bounds.local_rect(f32::NAN), Some([-1.0, -1.0, 1.0, 1.0]));
    assert_eq!(TipBounds::of_bytes(&[], 0, 0).local_rect(0.0), Some([-1.0, -1.0, 1.0, 1.0]));

    let lod0 = oil_bounds.local_rect(0.0).unwrap();
    let lod15 = oil_bounds.local_rect(1.5).unwrap();
    let lod3 = oil_bounds.local_rect(3.0).unwrap();
    let lod9 = oil_bounds.local_rect(9.0).unwrap();
    assert!(lod15[0] <= lod0[0] && lod15[1] <= lod0[1] && lod15[2] >= lod0[2] && lod15[3] >= lod0[3]);
    assert!(lod3[1] > -0.7 && lod3[3] < 0.7);
    assert_eq!(lod9, [-1.0, -1.0, 1.0, 1.0]);

    let extent = [4096u32, 4096u32];
    let mut wet_brush = default_brush(DefaultBrushPreset::Paintbrush);
    wet_brush.tip = BrushTip::Mask(AssetId::from("test:oil"));
    wet_brush.wet_mix = layer_core::BrushWetMix { pull: 0.3, charge_depletion: 0.015, ..Default::default() };
    let wet_style = DabStyle::for_brush(&wet_brush, StrokeTool::Brush);
    let d = 537.6f32;
    let r = d * 0.5;
    let stride = 16.128f32;
    let measure_qa = |style: &DabStyle, storage: StorageMode, bounds: &[TipBounds], count: usize, rot: [f32; 2]| -> (u32, f64) {
        let mut q = 0u64;
        let mut tile_size = 0u32;
        for phase in 0..8 {
            let x0 = 600.0 + phase as f32 * 8.0;
            let dabs: Vec<Dab> = (0..count).map(|i| {
                let mut dab = make_dab([x0 + i as f32 * stride, 2352.0], r, [1.0, 0.2, 0.1, 1.0], 1.0, 1.0);
                dab.rotation = rot;
                dab
            }).collect();
            for chunk in dabs.chunks(3) {
                let binned = bin_dabs(
                    style, chunk, extent, TipMetrics { side: 512, coverage: &[0.3], bounds, ..Default::default() },
                    RgbSpace::Srgb, storage, 0.0, [0.0; 4], [0.0; 4], [1, 1], None,
                );
                tile_size = binned.tile_size;
                let visits: u64 = binned.sub_tiles.iter().map(|(_, _, range)| u64::from(range.end - range.start)).sum();
                q += visits * u64::from(binned.tile_size).pow(2);
            }
        }
        (tile_size, q as f64 / (8.0 * count as f64 * f64::from(d) * f64::from(d)))
    };

    let (ts_full, qa_full) = measure_qa(&wet_style, StorageMode::ColorHdr16, &[], 48, [0.0, 1.0]);
    let (ts_oil, qa_oil) = measure_qa(&wet_style, StorageMode::ColorHdr16, &[oil_bounds], 48, [0.0, 1.0]);
    let (ts_knife, qa_knife) = measure_qa(&wet_style, StorageMode::ColorHdr16, &[knife_bounds], 42, [0.0, 1.0]);
    assert_eq!((ts_full, ts_oil, ts_knife), (64, 64, 64));
    assert!((qa_full - 1.203).abs() < 0.02, "full Q/A={qa_full:.4}");
    assert!((qa_oil - 0.745).abs() < 0.015, "oil Q/A={qa_oil:.4}");
    assert!((qa_knife - 0.705).abs() < 0.015, "knife Q/A={qa_knife:.4}");

    let rot45 = [std::f32::consts::FRAC_1_SQRT_2; 2];
    let (_, qa_oil45_full) = measure_qa(&wet_style, StorageMode::ColorHdr16, &[], 12, rot45);
    let (_, qa_oil45_tight) = measure_qa(&wet_style, StorageMode::ColorHdr16, &[oil_bounds], 12, rot45);
    assert!(qa_oil45_tight < qa_oil45_full * 0.55, "45 deg full={qa_oil45_full:.4} tight={qa_oil45_tight:.4}");

    let mut dry_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    dry_style.tip = BrushTip::Mask(AssetId::from("test:oil"));
    let (_, dry_full) = measure_qa(&dry_style, StorageMode::Scalar, &[], 12, [0.0, 1.0]);
    let (_, dry_tight) = measure_qa(&dry_style, StorageMode::Scalar, &[oil_bounds], 12, [0.0, 1.0]);
    assert!((dry_tight - 0.745).abs() < 0.02 && dry_tight < dry_full * 0.65, "dry full={dry_full:.4} tight={dry_tight:.4}");

    let mut ordered_style = ordered_tip::ordered(BrushAccumulation::Flow);
    ordered_style.tip = BrushTip::Mask(AssetId::from("test:oil"));
    let (_, ord_full) = measure_qa(&ordered_style, StorageMode::ColorSdr, &[], 12, [0.0, 1.0]);
    let (_, ord_tight) = measure_qa(&ordered_style, StorageMode::ColorSdr, &[oil_bounds], 12, [0.0, 1.0]);
    assert!(ord_tight < ord_full * 0.68, "ordered dry full={ord_full:.4} tight={ord_tight:.4}");

    let mut d0 = make_dab([512.0, 512.0], 200.0, [1.0; 4], 1.0, 1.0);
    let mut d1 = d0;
    d0.previous[3] = 0.0;
    d1.previous[3] = 1.0;
    let multi_bounds = [knife_bounds, TipBounds { extent: [512, 512], min: [0, 0], max: [512, 512] }];
    let b0 = bin_dabs(&dry_style, &[d0], extent, TipMetrics { side: 512, coverage: &[0.4, 1.0], bounds: &multi_bounds, ..Default::default() }, RgbSpace::Srgb, StorageMode::Scalar, 0.0, [0.0; 4], [0.0; 4], [1, 1], None);
    let b1 = bin_dabs(&dry_style, &[d1], extent, TipMetrics { side: 512, coverage: &[0.4, 1.0], bounds: &multi_bounds, ..Default::default() }, RgbSpace::Srgb, StorageMode::Scalar, 0.0, [0.0; 4], [0.0; 4], [1, 1], None);
    assert!(b0.sub_tiles.len() < b1.sub_tiles.len());

    let edge_dab = make_dab([5.0, 200.0], 100.0, [1.0; 4], 1.0, 1.0);
    let right_only = TipBounds { extent: [256, 256], min: [200, 100], max: [250, 150] };
    let b_zero = bin_dabs(&wet_style, &[edge_dab], [512, 512], TipMetrics { side: 64, coverage: &[0.0], bounds: &[zero_bounds], ..Default::default() }, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None);
    assert!(b_zero.sub_tiles.is_empty() && b_zero.radii.len() == 1 && b_zero.extras.len() == 1);
    let mut left_flipped = edge_dab;
    left_flipped.texture_sign = [-1.0, 1.0];
    let b_off = bin_dabs(&wet_style, &[left_flipped], [512, 512], TipMetrics { side: 256, coverage: &[0.1], bounds: &[right_only], ..Default::default() }, RgbSpace::Srgb, StorageMode::ColorHdr16, 0.0, [0.0; 4], [0.0; 4], [1, 1], None);
    assert!(b_off.sub_tiles.is_empty() && b_off.radii.len() == 1 && b_off.extras.len() == 1);
}

#[test]
fn tip_bounds_gpu_handles_zero_tip_off_canvas_reload_rim_flip_mip_and_split_frames() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace};

    let extent = [256u32, 256u32];
    let mut doc = paint_document(extent, "tip-bounds-gpu");
    let base = rgba8_source(extent, |x, y| {
        if x < 128 { [220, 40, 30, 255] } else if y < 128 { [30, 60, 220, 255] } else { [0, 0, 0, 0] }
    });
    paint_mut(&mut doc).base = Some(PaintBase::new(base.into()));
    let tid = target(&doc);

    let zero_id = AssetId::from("test:tb-zero");
    let mut r_zero = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r_zero.upload_mask(&zero_id, 64, 64, 64, &vec![0u8; 64 * 64]).unwrap();
    let mut zero_brush = default_brush(DefaultBrushPreset::Paintbrush);
    zero_brush.tip = BrushTip::Mask(zero_id);
    zero_brush.wet_mix = BrushWetMix { pull: 0.5, charge: 1.0, attack: 1.0, dilution: 0.5, ..Default::default() };
    let zero_dab = Dab { dilution: zero_brush.wet_mix.dilution, contact: [1.0, 0.0, 0.0, 1.0], ..make_dab([128.0, 128.0], 48.0, [0.0, 1.0, 0.0, 1.0], 1.0, 1.0) };
    submit_settled(&mut r_zero, FramePacket {
        reset_layers: true,
        dabs: &[zero_dab],
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&zero_brush, StrokeTool::Brush), extent)],
        ..packet(doc.scene(), extent)
    });
    let mut r_base = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r_base, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let base_px = canonical_pixels(&mut r_base);
    assert_eq!(canonical_pixels(&mut r_zero), base_px, "zero-tip wet stroke must leave canvas bit-identical");

    let asym_id = AssetId::from("test:tb-asym");
    let mut asym = vec![0u8; 256 * 256];
    for y in 108..148 {
        for x in 192..248 {
            asym[y * 256 + x] = 255;
        }
    }
    let run_reload = |split: bool| {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.upload_mask(&asym_id, 256, 256, 256, &asym).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.tip = BrushTip::Mask(asym_id.clone());
        brush.wet_mix = BrushWetMix {
            pull: 0.4, charge: 1.0, attack: 1.0, dilution: 0.5, charge_depletion: 0.2,
            blur: 0.25, mix_space: ColorMixSpace::Paint, ..Default::default()
        };
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let d0 = Dab {
            texture_sign: [-1.0, 1.0],
            contact: [1.0, 0.0, 0.0, 1.0],
            dilution: brush.wet_mix.dilution,
            ..make_dab([20.0, 128.0], 80.0, [0.95, 0.9, 0.1, 1.0], 1.0, 1.0)
        };
        let d1 = Dab {
            texture_sign: [-1.0, 1.0],
            rotation: [0.6, 0.8],
            contact: [1.0, 0.0, 0.5, 1.0],
            dilution: brush.wet_mix.dilution,
            ..make_dab([150.25, 128.75], 60.0, [0.95, 0.9, 0.1, 1.0], 1.0, 1.0)
        };
        let d2 = Dab {
            texture_sign: [1.0, -1.0],
            rotation: [-0.8, 0.6],
            contact: [1.0, 0.0, 1.0, 1.0],
            dilution: brush.wet_mix.dilution,
            ..make_dab([140.5, 110.5], 12.0, [0.1, 0.9, 0.2, 1.0], 1.0, 1.0)
        };
        if split {
            submit_ready(&mut r, FramePacket {
                reset_layers: true,
                dabs: &[d0],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            });
            submit_ready(&mut r, FramePacket {
                dabs: &[d1],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 1, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            });
            submit_settled(&mut r, FramePacket {
                dabs: &[d2],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 1, style, extent)],
                ..packet(doc.scene(), extent)
            });
        } else {
            submit_settled(&mut r, FramePacket {
                reset_layers: true,
                dabs: &[d0, d1, d2],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 3, style, extent)],
                ..packet(doc.scene(), extent)
            });
        }
        canonical_pixels(&mut r)
    };
    let single = run_reload(false);
    let split = run_reload(true);
    assert_eq!(single, split, "split-frame wet stroke with off-canvas painted strip must match single batch bit-for-bit");
    assert_ne!(single, base_px);

    let doc_rim = paint_document(extent, "tip-bounds-rim");
    let rim_tid = target(&doc_rim);
    let rim_id = AssetId::from("test:tb-rim");
    let mut rim = vec![0u8; 256 * 256];
    rim[128 * 256] = 255;
    rim[128 * 256 + 255] = 255;
    let mut r_rim = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r_rim.upload_mask(&rim_id, 256, 256, 256, &rim).unwrap();
    let mut dry_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    dry_style.tip = BrushTip::Mask(rim_id);
    let rim_mip0 = Dab { rotation: [0.0, 1.0], ..make_dab([128.5, 128.5], 128.0, [0.0, 1.0, 0.0, 1.0], 1.0, 1.0) };
    let rim_mip1 = Dab { rotation: [0.0, 1.0], ..make_dab([128.5, 128.5], 64.0, [0.0, 0.0, 1.0, 1.0], 1.0, 1.0) };
    submit_settled(&mut r_rim, FramePacket {
        reset_layers: true,
        dabs: &[rim_mip0, rim_mip1],
        dab_batches: &[make_batch(rim_tid, 1, DabBatchKind::Persistent, true, true, 0, 2, dry_style, extent)],
        ..packet(doc_rim.scene(), extent)
    });
    let rim_px = canonical_pixels(&mut r_rim);
    assert!((rim_px[256 + 128][1] - 0.25).abs() < 0.02 && (rim_px[255 * 256 + 128][1] - 0.25).abs() < 0.02, "mip-0 one-texel rim pixels must paint");
    assert!((rim_px[65 * 256 + 128][2] - 16.0 / 255.0).abs() < 0.01 && (rim_px[191 * 256 + 128][2] - 16.0 / 255.0).abs() < 0.01, "mip-1 one-texel rim pixels must paint");

    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue};
    let mut undo_doc = doc.clone();
    undo_doc.working.occurrence = Some(crate::layer_tests::placement::occurrence_id(&undo_doc));
    undo_doc.working.target = Some(target(&undo_doc));
    let mut undo_r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    undo_r.upload_mask(&asym_id, 256, 256, 256, &asym).unwrap();
    let (mut producer, consumer) = input_queue(64);
    let mut engine = CanvasEngine::new(undo_r, undo_doc, consumer, crate::test_support::view(extent), ViewTransform::IDENTITY).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    let mut undo_brush = default_brush(DefaultBrushPreset::Paintbrush);
    undo_brush.tip = BrushTip::Mask(asym_id);
    undo_brush.diameter = 120.0;
    undo_brush.spacing = 0.1;
    undo_brush.stabilization.strength = 0.0;
    undo_brush.color_rgba_linear = [0.95, 0.9, 0.1, 1.0];
    undo_brush.wet_mix = BrushWetMix { pull: 0.4, charge: 1.0, attack: 1.0, dilution: 0.5, blur: 0.15, mix_space: ColorMixSpace::Paint, ..Default::default() };
    engine.set_brush(undo_brush).unwrap();
    let mut ts = 1_000_000u64;
    settle_strokes(&mut engine, &mut ts);
    let before_undo = canonical_pixels(engine.backend_mut());
    for (seq, (phase, x, y)) in [(1u64, (PenPhase::Down, 40.0, 128.0)), (2, (PenPhase::Move, 140.0, 128.0)), (3, (PenPhase::Up, 200.0, 128.0))] {
        producer.push(PenEvent {
            device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: 0,
            surface_position: Point { x, y }, pressure: if matches!(phase, PenPhase::Up) { 0.0 } else { 1.0 },
            tilt_radians: [0.0, 0.0], twist_radians: 0.0, distance: 0.0, phase, tool: ToolKind::Pen, flags: SampleFlags::PRIMARY,
        }).unwrap();
        ts += 8_000_000;
    }
    settle_strokes(&mut engine, &mut ts);
    let after_stroke = canonical_pixels(engine.backend_mut());
    assert_ne!(after_stroke, before_undo);
    assert!(engine.undo().unwrap());
    settle_strokes(&mut engine, &mut ts);
    assert_eq!(canonical_pixels(engine.backend_mut()), before_undo, "undo must restore exact pre-stroke bytes");
    assert!(engine.redo().unwrap());
    settle_strokes(&mut engine, &mut ts);
    assert_eq!(canonical_pixels(engine.backend_mut()), after_stroke, "redo must restore exact post-stroke bytes");
}

#[test]
fn wet_deposit_scalar_loop_preserves_odd_width_untouched_lanes_and_group_splits() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
    use layer_core::{
        BrushBlendMode, BrushGrain, BrushWetMix, ColorMixSpace, GrainBlendMode,
        GrainPlacement, TipSecondColor, WetTransparency,
    };

    let extent = [129u32, 65u32];
    let mut doc = paint_document(extent, "wet-scalar-odd-width");
    let base = rgba8_source(extent, |x, y| {
        if x < 64 {
            [210, 50, 30, 255]
        } else if y < 32 {
            [35, 90, 210, 140]
        } else {
            [0, 0, 0, 0]
        }
    });
    paint_mut(&mut doc).base = Some(PaintBase::new(base.into()));
    let tid = target(&doc);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.tip = BrushTip::AnalyticEllipse;
    brush.rendering.anti_aliasing = false;
    brush.rendering.accumulation = BrushAccumulation::Max;
    brush.opacity = 1.0;
    brush.flow = 1.0;
    brush.hardness = 1.0;
    brush.grain = None;
    brush.color_rgba_linear = [0.1, 0.85, 0.2, 1.0];
    brush.wet_mix = BrushWetMix {
        dilution: 0.4,
        pull: 0.6,
        attack: 1.0,
        charge: 1.0,
        mix_space: ColorMixSpace::Paint,
        ..Default::default()
    };
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let col_dab = |x: f32, opacity: f32, dist: f32| Dab {
        radii: [0.45, 24.0],
        contact: [1.0, 0.0, dist, 1.0],
        dilution: brush.wet_mix.dilution,
        ..make_dab([x, 32.5], 1.0, [0.1, 0.85, 0.2, 1.0], opacity, 1.0)
    };
    let batch1 = [col_dab(64.5, 0.4, 0.0), col_dab(67.5, 0.4, 0.1), col_dab(128.5, 0.4, 0.2)];
    let batch2 = [
        col_dab(65.5, 0.9, 0.3),
        col_dab(66.5, 0.9, 0.4),
        Dab { radii: [0.95, 24.0], ..col_dab(68.5, 0.9, 0.5) },
    ];
    let batch3 = [col_dab(64.5, 0.4, 0.6), col_dab(67.5, 0.4, 0.7), col_dab(128.5, 0.4, 0.8)];

    let mut r_after_1 = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(
        &mut r_after_1,
        FramePacket {
            reset_layers: true,
            dabs: &batch1,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 3, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px1 = canonical_pixels(&mut r_after_1);

    let mut r_all = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_ready(
        &mut r_all,
        FramePacket {
            reset_layers: true,
            dabs: &batch1,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 3, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_ready(
        &mut r_all,
        FramePacket {
            dabs: &batch2,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, false, 0, 3, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    )
    .unwrap();
    submit_settled(
        &mut r_all,
        FramePacket {
            dabs: &batch3,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 3, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        },
    );
    let px_all = canonical_pixels(&mut r_all);
    let row = 20 * extent[0] as usize;
    assert_eq!(px_all[row + 64], px1[row + 64], "left untouched lane amount and color must survive right-lane triple");
    assert_eq!(px_all[row + 67], px1[row + 67], "right untouched lane amount and color must survive left-lane triple");
    assert_eq!(px_all[row + 128], px1[row + 128], "odd-width rightmost lane amount and color must persist");
    assert_ne!(px_all[row + 65], px1[row + 65], "right-only lane must paint");
    assert_ne!(px_all[row + 66], px1[row + 66], "left-only lane must paint");
    assert_eq!(px_all[row + 70], px1[row + 70], "untouched pair must stay identical");
    assert_eq!(px_all[row + 71], px1[row + 71], "untouched pair must stay identical");

    let second_id = AssetId::from("test:scalar-wet-second");
    let mut second_mask = vec![0u8; 64 * 64];
    for y in 0..64 {
        for x in 0..64 {
            second_mask[y * 64 + x] = if x < 32 { 255 } else { 40 };
        }
    }
    let grain_id = AssetId::from("test:scalar-wet-grain");
    let mut grain_mask = vec![0u8; 64 * 64];
    for y in 0..64 {
        for x in 0..64 {
            grain_mask[y * 64 + x] = (((x * 13 + y * 29) ^ (x * y)) & 0xff) as u8;
        }
    }
    let variants = [
        (SampleDepth::U8, ColorMixSpace::Paint, WetTransparency::Fill, BrushBlendMode::Normal, None, 0.25, false),
        (SampleDepth::U8, ColorMixSpace::Oklab, WetTransparency::Keep, BrushBlendMode::Normal, Some(GrainPlacement::CanvasFixed), 0.0, true),
        (SampleDepth::U8, ColorMixSpace::Classic, WetTransparency::Smear, BrushBlendMode::Behind, Some(GrainPlacement::Moving), 0.0, false),
        (SampleDepth::F32, ColorMixSpace::LinearRgb, WetTransparency::Fill, BrushBlendMode::Multiply, Some(GrainPlacement::CanvasFixed), 0.15, true),
    ];
    for (vi, (depth, mix_space, transparency, blend_mode, grain_place, blur, two_color)) in variants.into_iter().enumerate() {
        let mut vdoc = doc.clone();
        let root = vdoc.artwork.root;
        vdoc.artwork.compositions.get_mut(root).unwrap().color = DocumentColor { space: RgbSpace::Srgb, depth };
        let vdoc = Document::from_artwork(vdoc.artwork).unwrap();
        let vtid = target(&vdoc);
        let mut vb = default_brush(DefaultBrushPreset::HogFlat);
        vb.diameter = 44.0;
        vb.rendering.blend_mode = blend_mode;
        vb.wet_mix = BrushWetMix {
            dilution: 0.45,
            pull: 0.55,
            attack: 0.9,
            charge: 0.9,
            charge_depletion: 0.1,
            blur,
            mix_space,
            transparency,
            ..Default::default()
        };
        vb.grain = grain_place.map(|placement| BrushGrain {
            depth: 0.7,
            texture: Some(grain_id.clone()),
            placement,
            mode: GrainBlendMode::Multiply,
            scale: 1.0,
            ..Default::default()
        });
        vb.second_color = two_color.then(|| TipSecondColor {
            tip: BrushTip::Mask(second_id.clone()),
            strength: 0.85,
        });
        vb.color_dynamics.secondary_color_rgba_linear = [0.95, 0.85, 0.1, 1.0];
        let mut vstyle = DabStyle::for_brush(&vb, StrokeTool::Brush);
        if vi == 0 {
            let poly = [[16.0, 4.0], [118.0, 4.0], [118.0, 60.0], [16.0, 60.0]].map(|[x, y]| Point { x, y });
            vstyle.selection = Some(Arc::new(Selection::polygon(poly.to_vec()).unwrap()));
        }
        let vdabs: Vec<Dab> = (0..7)
            .map(|i| {
                let mut d = make_dab(
                    [28.25 + i as f32 * 14.5, 18.75 + (i % 3) as f32 * 10.5],
                    if i == 6 { 6.0 } else { 22.0 },
                    [0.9, 0.2, 0.15, 1.0],
                    0.85,
                    0.9,
                );
                d.rotation = [(i as f32 * 0.4).cos(), (i as f32 * 0.4).sin()];
                d.texture_sign = if i % 2 == 0 { [1.0, 1.0] } else { [-1.0, 1.0] };
                d.contact = [0.85, 0.25, i as f32 * 0.08, 1.0];
                d
            })
            .collect();

        let run_v = |split: bool| {
            let mut r = WgpuRasterizer::new_native_headless(vdoc.composition().color).unwrap();
            r.upload_mask(&second_id, 64, 64, 64, &second_mask).unwrap();
            r.upload_mask(&grain_id, 64, 64, 64, &grain_mask).unwrap();
            if split {
                for (si, (a, b)) in [(0usize, 3usize), (3, 6), (6, 7)].into_iter().enumerate() {
                    submit_ready(
                        &mut r,
                        FramePacket {
                            reset_layers: si == 0,
                            dabs: &vdabs[a..b],
                            dab_batches: &[make_batch(vtid, 1, DabBatchKind::Persistent, si == 0, false, 0, (b - a) as u32, vstyle.clone(), extent)],
                            ..packet(vdoc.scene(), extent)
                        },
                    )
                    .unwrap();
                }
                submit_settled(
                    &mut r,
                    FramePacket {
                        dabs: &[],
                        dab_batches: &[make_batch(vtid, 1, DabBatchKind::Persistent, false, true, 0, 0, vstyle.clone(), extent)],
                        ..packet(vdoc.scene(), extent)
                    },
                );
            } else {
                submit_settled(
                    &mut r,
                    FramePacket {
                        reset_layers: true,
                        dabs: &vdabs,
                        dab_batches: &[make_batch(vtid, 1, DabBatchKind::Persistent, true, true, 0, vdabs.len() as u32, vstyle.clone(), extent)],
                        ..packet(vdoc.scene(), extent)
                    },
                );
            }
            canonical_pixels(&mut r)
        };
        assert_eq!(
            run_v(false),
            run_v(true),
            "variant {vi} split-frame wet stroke across group boundaries must match single batch bit-for-bit"
        );
    }
}

#[test]
fn wet_stamp_displays_live_paint_during_contact_at_fit_zoom() {
    use layer_core::{BrushTaper, DefaultBrushPreset, TaperMode};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };

    let extent = [2048u32, 512];
    let zoom = 0.25f32;
    let inv_zoom = 1.0 / zoom;
    let surface = [
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ];
    let mut view = crate::test_support::view(surface);
    view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [inv_zoom, 0.0, 0.0, inv_zoom, 0.0, 0.0],
    };

    let mut doc = Document::new(
        layer_core::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Wet live".into(), paper: "Paper".into() },
    );
    let working = doc.scene().order()[0];
    let tid = doc.scene().source_target(working).unwrap();
    doc.working.occurrence = Some(working);
    doc.working.target = Some(tid);

    let (mut input, consumer) = input_queue(256);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (wake_tx, wake_rx) = std::sync::mpsc::channel::<()>();
    r.set_preparation_wake(std::sync::Arc::new(move || {
        let _ = wake_tx.send(());
    }));
    let mut engine = CanvasEngine::new(r, doc, consumer, view, view_xform).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: true,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        crate::test_support::wait_until("engine must settle", || {
            *ts += 16_000_000;
            engine.backend_mut().poll_startup().unwrap();
            engine.render_frame_at(*ts).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            let pending = (
                engine.backend().artwork_frame.is_none(),
                engine.has_pending_input(),
                engine.has_pending_document_edits(),
                engine.backend().has_pending_submission(),
                !engine.backend().settled(),
            );
            if pending == (false, false, false, false, false) {
                Ok(())
            } else {
                if engine.backend().next_frame() != layer_render::FrameDemand::Work
                    && !engine.has_pending_input()
                    && !engine.has_pending_document_edits()
                {
                    let _ = wake_rx.recv_timeout(Duration::from_millis(10));
                }
                Err(pending)
            }
        });
    };

    let mut ts = 100_000_000u64;
    let mut seq = 1u64;
    settle(&mut engine, &mut ts);
    let mut presenter = crate::ViewportPresenter::for_surface(
        engine.backend(),
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    let baseline = pollster::block_on(presenter.readback_rgba8(engine.backend(), view, [1.0; 4]))
        .unwrap();

    let front_doc_x = |img: &layer_render::ReadbackImage| -> Option<f32> {
        let mut rightmost = None;
        for y in 0..img.height {
            let row = y as usize * img.stride as usize;
            let base_row = y as usize * baseline.stride as usize;
            for x in 0..img.width {
                let i = row + x as usize * 4;
                let bi = base_row + x as usize * 4;
                let dark = baseline.bytes[bi].saturating_sub(img.bytes[i])
                    .max(baseline.bytes[bi + 1].saturating_sub(img.bytes[i + 1]))
                    .max(baseline.bytes[bi + 2].saturating_sub(img.bytes[i + 2]));
                if dark >= 8 {
                    rightmost = Some(rightmost.map_or(x, |best: u32| best.max(x)));
                }
            }
        }
        rightmost.map(|sx| (sx as f32 + 0.5) * inv_zoom)
    };

    let start_x = 150.0f32;
    let end_x = 1900.0f32;
    let y = 256.0f32;

    for (label, preset, diameter, tool, mode, steps, check_steps) in [
        ("HogFlat-512-mouse-auto", DefaultBrushPreset::HogFlat, 512.0, ToolKind::Mouse, TaperMode::Auto, 12usize, [4usize, 9]),
        ("HogFlat-512-finger-auto", DefaultBrushPreset::HogFlat, 512.0, ToolKind::Finger, TaperMode::Auto, 12, [4, 9]),
        ("PaintingKnife-512-mouse-auto", DefaultBrushPreset::PaintingKnife, 512.0, ToolKind::Mouse, TaperMode::Auto, 12, [4, 9]),
        ("HogFlat-110-mouse-auto", DefaultBrushPreset::HogFlat, 110.0, ToolKind::Mouse, TaperMode::Auto, 16, [4, 14]),
        ("HogFlat-2048-mouse-auto", DefaultBrushPreset::HogFlat, 2048.0, ToolKind::Mouse, TaperMode::Auto, 10, [4, 8]),
        ("HogFlat-512-pen-fixed", DefaultBrushPreset::HogFlat, 512.0, ToolKind::Pen, TaperMode::Fixed, 12, [4, 9]),
        ("HogFlat-2048-pen-off", DefaultBrushPreset::HogFlat, 2048.0, ToolKind::Pen, TaperMode::Off, 10, [4, 8]),
    ] {
        let mut brush = default_brush(preset);
        brush.diameter = diameter;
        brush.stabilization.strength = 0.1;
        brush.color_rgba_linear = [0.02, 0.02, 0.02, 1.0];
        brush.taper = BrushTaper { mode, ..Default::default() };
        engine.set_brush(brush).unwrap();
        settle(&mut engine, &mut ts);

        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let x = start_x + (end_x - start_x) * t;
            let phase = if i == 0 {
                PenPhase::Down
            } else if i == steps {
                PenPhase::Up
            } else {
                PenPhase::Move
            };
            ts += 16_000_000;
            input
                .push(PenEvent {
                    device_id: 1,
                    sequence: seq,
                    timestamp_ns: ts,
                    view_revision: 0,
                    phase,
                    tool,
                    surface_position: Point { x: x * zoom, y: y * zoom },
                    pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    flags: SampleFlags::PRIMARY,
                })
                .unwrap();
            seq += 1;
            crate::test_support::wait_until(format!("{label} step {i}: drain"), || {
                engine.backend_mut().poll_startup().unwrap();
                engine.render_frame_at(ts).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                let pending = (
                    engine.has_pending_input(),
                    engine.backend().has_pending_submission(),
                    engine.backend().compiling_shaders(),
                );
                if !pending.0 && !pending.1 {
                    Ok(())
                } else {
                    ts += 16_000_000;
                    Err(pending)
                }
            });
            if check_steps.contains(&i) {
                assert!(engine.has_active_stroke(), "{label} step {i}: stroke must still be active");
                let displayed = pollster::block_on(
                    presenter.readback_rgba8(engine.backend(), view, [1.0; 4]),
                )
                .unwrap();
                let front = front_doc_x(&displayed).unwrap_or_else(|| {
                    panic!("{label} step {i} (pointer x={x:.1}): no displayed paint during contact");
                });
                let lag = x - front;
                let max_lag = 260.0 + 0.1 * diameter;
                assert!(
                    lag <= max_lag,
                    "{label} step {i}: displayed paint front {front:.1} trails pointer {x:.1} by {lag:.1} doc px (limit {max_lag:.1})"
                );
            }
        }
        settle(&mut engine, &mut ts);
        let final_img = pollster::block_on(
            presenter.readback_rgba8(engine.backend(), view, [1.0; 4]),
        )
        .unwrap();
        assert!(front_doc_x(&final_img).is_some(), "{label}: final displayed stroke must be visible");
        assert!(engine.undo().unwrap());
        settle(&mut engine, &mut ts);
    }
}

#[test]
fn contact_mode_zero_below_threshold_gaps_stay_empty_and_follows_stroke_uv() {
    let extent = [128u32, 128];
    let make_doc = || doc_with_color(extent, DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 });
    let mut r = WgpuRasterizer::new_native_headless(DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 }).unwrap();
    let run_one = |r: &mut WgpuRasterizer, doc: &Document, batch: DabBatch, dabs: &[Dab]| {
        let empty = doc.target_raster(batch.target).unwrap().clone();
        submit_settled(r, FramePacket { restore_rasters: &[(batch.target, empty)], ..packet(doc.scene(), extent) });
        submit_settled(r, FramePacket { dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) });
    };

    let flat_id = AssetId::from("test:contact-flat-30");
    let flat_bytes = vec![77u8; 64 * 64];
    let zero_id = AssetId::from("test:contact-flat-zero");
    let zero_bytes = vec![0u8; 64 * 64];
    let band_id = AssetId::from("test:contact-half-band");
    let mut band_bytes = vec![0u8; 64 * 64];
    for y in 32..64usize {
        for x in 0..64usize {
            band_bytes[y * 64 + x] = 255;
        }
    }
    let wide_band_id = AssetId::from("test:contact-wide-512-band");
    let mut wide_band_bytes = vec![0u8; 512 * 64];
    for y in 32..64usize {
        for x in 0..512usize {
            wide_band_bytes[y * 512 + x] = 255;
        }
    }
    let stripe_u_id = AssetId::from("test:contact-u-half-stripe");
    let mut stripe_u_bytes = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 32..64usize {
            stripe_u_bytes[y * 64 + x] = 255;
        }
    }
    for (id, bytes) in [
        (&flat_id, &flat_bytes),
        (&zero_id, &zero_bytes),
        (&band_id, &band_bytes),
        (&stripe_u_id, &stripe_u_bytes),
    ] {
        r.prepare_asset(id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes }).unwrap();
    }
    r.prepare_asset(&wide_band_id, HostImage { width: 512, height: 64, stride: 512, format: PixelFormat::R8Unorm, bytes: &wide_band_bytes }).unwrap();

    let contact_grain = |texture: AssetId, placement: GrainPlacement, gaps_stay_empty: bool| BrushGrain {
        texture: Some(texture),
        depth: 1.0,
        placement,
        mode: GrainBlendMode::Contact,
        contact_fill: 1.0,
        interior_streaks: 0.0,
        edge_softness: 0.04,
        texture_width: 1.0,
        repeat_length: 4.0,
        start_at_stroke_start: true,
        repeat_across: false,
        gaps_stay_empty,
        contact_gain: 1.4,
        contact_contrast: 1.3,
        contact_rim_relief: 0.0,
        contact_rim_fade: 0.05,
        ..BrushGrain::default()
    };

    let doc = make_doc();
    let t = target(&doc);
    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.diameter = 40.0;
    style.grain = Some(contact_grain(flat_id.clone(), GrainPlacement::CanvasFixed, false));
    let mut dab = make_dab([64.0, 64.0], 20.0, [0.1, 0.2, 0.6, 1.0], 1.0, 1.0);
    dab.material[0] = 0.2;
    dab.contact[1] = 0.04;
    run_one(&mut r, &doc, make_batch(t, 10, DabBatchKind::Persistent, true, true, 0, 1, style, extent), &[dab]);
    let below = canonical_pixels(&mut r);
    assert!(below.iter().all(|p| p[3] == 0.0), "coverage must be exact zero below Contact threshold");

    for wet in [false, true] {
        let doc_eq = make_doc();
        let teq = target(&doc_eq);
        let mut s_eq = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        s_eq.diameter = 40.0;
        if wet {
            s_eq.wet_mix = layer_core::BrushWetMix {
                amount_of_paint: 1.0, density: 1.0, charge: 1.0, attack: 1.0, pull: 0.2, ..Default::default()
            };
        }
        let mut g_eq = contact_grain(zero_id.clone(), GrainPlacement::FollowsStroke, true);
        g_eq.contact_contrast = 0.2;
        s_eq.grain = Some(g_eq);
        let mut d_eq = make_dab([64.0, 64.0], 20.0, [0.1, 0.2, 0.6, 1.0], 1.0, 1.0);
        d_eq.material[0] = 0.2;
        d_eq.contact[1] = 0.04;
        d_eq.previous_contact = [0.0, 0.0, 0.0, 40.0];
        run_one(&mut r, &doc_eq, make_batch(teq, 18 + u64::from(wet), DabBatchKind::Persistent, true, true, 0, 1, s_eq, extent), &[d_eq]);
        let eq_px = canonical_pixels(&mut r);
        assert!(eq_px.iter().all(|p| p[3] == 0.0), "wet={wet}: exact num==0 at B=0, load=S=0.2 must not leak 1/65535");
    }

    let doc_zf = make_doc();
    let tzf = target(&doc_zf);
    let mut s_zf = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    s_zf.diameter = 48.0;
    let mut g_zf = contact_grain(band_id.clone(), GrainPlacement::FollowsStroke, true);
    g_zf.contact_fill = 0.0;
    s_zf.grain = Some(g_zf);
    let mut d_zf = make_dab([64.0, 64.0], 24.0, [0.1, 0.2, 0.6, 1.0], 1.0, 1.0);
    d_zf.material[0] = 0.0;
    d_zf.contact[1] = 0.04;
    d_zf.previous_contact = [0.0, 0.0, 0.0, 48.0];
    run_one(&mut r, &doc_zf, make_batch(tzf, 17, DabBatchKind::Persistent, true, true, 0, 1, s_zf, extent), &[d_zf]);
    let zf_px = canonical_pixels(&mut r);
    assert_eq!(pixel_at(&zf_px, extent[0], 64, 52)[3], 0.0, "zero Fill gaps must hold B==0 empty");
    assert!(pixel_at(&zf_px, extent[0], 64, 76)[3] > 0.9, "zero Fill gaps must still paint white peaks B==1");

    for (vary_color, wet) in [(false, false), (true, false), (false, true)] {
        let mut s_clamped = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        s_clamped.diameter = 48.0;
        if wet {
            s_clamped.wet_mix = layer_core::BrushWetMix {
                amount_of_paint: 1.0,
                density: 1.0,
                charge: 1.0,
                attack: 1.0,
                pull: 0.2,
                ..Default::default()
            };
        }
        s_clamped.grain = Some(contact_grain(band_id.clone(), GrainPlacement::FollowsStroke, true));
        let mut s_open = s_clamped.clone();
        s_open.grain.as_mut().unwrap().gaps_stay_empty = false;

        let make_dabs = |load: f32| {
            let mut a = make_dab([64.0, 64.0], 24.0, [0.1, 0.2, 0.6, 1.0], 1.0, 1.0);
            a.material[0] = load;
            a.contact[1] = 0.04;
            a.contact[2] = 0.5;
            a.previous_contact = [0.0, 0.0, 0.0, 48.0];
            if vary_color {
                let mut b = a;
                b.color_rgba_linear = [0.7, 0.15, 0.1, 1.0];
                vec![a, b]
            } else {
                vec![a]
            }
        };
        let d_clamped = make_dabs(1.3);
        let d_open = make_dabs(2.4);

        let doc_c = make_doc();
        let tc = target(&doc_c);
        run_one(&mut r, &doc_c, make_batch(tc, 11, DabBatchKind::Persistent, true, true, 0, d_clamped.len() as u32, s_clamped.clone(), extent), &d_clamped);
        let px_clamped = canonical_pixels(&mut r);

        let doc_o = make_doc();
        let to = target(&doc_o);
        run_one(&mut r, &doc_o, make_batch(to, 12, DabBatchKind::Persistent, true, true, 0, d_open.len() as u32, s_open, extent), &d_open);
        let px_open = canonical_pixels(&mut r);

        let top_dark_clamped = pixel_at(&px_clamped, extent[0], 64, 52)[3];
        let bot_white_clamped = pixel_at(&px_clamped, extent[0], 64, 76)[3];
        let top_dark_open = pixel_at(&px_open, extent[0], 64, 52)[3];
        assert_eq!(top_dark_clamped, 0.0, "gaps_stay_empty must hold B==0 exact zero (vary={vary_color}, wet={wet})");
        assert!(bot_white_clamped > 0.9, "B==1 band must paint (vary={vary_color}, wet={wet}): {bot_white_clamped}");
        assert!(top_dark_open > 0.5, "open load > S paints B==0 (vary={vary_color}, wet={wet}): {top_dark_open}");

        if !vary_color && !wet {
            let req = BrushStampRequest {
                style: s_clamped,
                dabs: d_clamped,
                bounds: Rect::from_extent(extent),
                shape_strength: None,
                size: extent,
                colored_ground: None,
                pad: false,
            };
            let prev = stamp_preview_readback(&mut r, req, 13);
            let ch = (prev.stride / prev.width).max(1) as usize;
            let a_dark = prev.bytes[52 * prev.stride as usize + 64 * ch + ch - 1];
            let a_white = prev.bytes[76 * prev.stride as usize + 64 * ch + ch - 1];
            assert_eq!(a_dark, 0, "preview gaps_stay_empty must hold B==0 zero");
            assert!(a_white > 220, "preview B==1 band must paint: {a_white}");
        }
    }

    let angle = 0.5_f32;
    let (sa, ca) = angle.sin_cos();
    let d0 = 32.0_f32;
    let repeat = 4.0_f32;
    let origin = [24.0_f32, 32.0_f32];
    let mut overlap_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    overlap_style.diameter = d0;
    overlap_style.grain = Some(BrushGrain {
        texture: Some(stripe_u_id.clone()),
        placement: GrainPlacement::FollowsStroke,
        mode: GrainBlendMode::Contact,
        repeat_length: repeat,
        texture_width: 1.0,
        start_at_stroke_start: true,
        edge_softness: 0.02,
        contact_gain: 1.0,
        contact_contrast: 1.0,
        contact_rim_relief: 0.0,
        contact_rim_fade: 0.05,
        ..BrushGrain::default()
    });
    let mut dabs = Vec::new();
    for i in 0..6 {
        let s = i as f32 * 14.0;
        let px = origin[0] + s * ca;
        let py = origin[1] + s * sa;
        let scatter = if i % 2 == 0 { 4.0 } else { -4.0 };
        let cx = px - scatter * sa;
        let cy = py + scatter * ca;
        let mut d = make_dab([cx, cy], 16.0, [0.1, 0.3, 0.7, 1.0], 1.0, 1.0);
        d.material[0] = 0.9;
        d.contact[1] = 0.02;
        d.contact[2] = s / d0;
        d.previous = [0.0, cx - px, cy - py, 0.0];
        d.previous_contact = [0.0, 0.0, angle, d0];
        dabs.push(d);
    }
    let doc_uv = make_doc();
    let tuv = target(&doc_uv);
    run_one(&mut r, &doc_uv, make_batch(tuv, 14, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, overlap_style, extent), &dabs);
    let px_uv = canonical_pixels(&mut r);
    let before_s = 0.35 * repeat * d0;
    let after_s = 0.65 * repeat * d0;
    let p_before = pixel_at(&px_uv, extent[0], (origin[0] + before_s * ca) as u32, (origin[1] + before_s * sa) as u32)[3];
    let p_after = pixel_at(&px_uv, extent[0], (origin[0] + after_s * ca) as u32, (origin[1] + after_s * sa) as u32)[3];
    assert_eq!(p_before, 0.0, "overlapping dabs with scatter must agree on U<0.5 empty half");
    assert!(p_after > 0.9, "overlapping dabs with scatter must agree on U>0.5 painted half: {p_after}");

    let mut clamp_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    clamp_style.diameter = 64.0;
    clamp_style.grain = Some(BrushGrain {
        texture: Some(band_id.clone()),
        placement: GrainPlacement::FollowsStroke,
        mode: GrainBlendMode::Contact,
        texture_width: 0.25,
        repeat_length: 4.0,
        start_at_stroke_start: true,
        repeat_across: false,
        edge_softness: 0.02,
        contact_rim_relief: 0.0,
        contact_rim_fade: 0.05,
        ..BrushGrain::default()
    });
    let mut tile_style = clamp_style.clone();
    tile_style.grain.as_mut().unwrap().repeat_across = true;
    let mut wide_dab = make_dab([64.0, 64.0], 30.0, [0.2, 0.4, 0.2, 1.0], 1.0, 1.0);
    wide_dab.material[0] = 0.9;
    wide_dab.contact[1] = 0.02;
    wide_dab.previous_contact = [0.0, 0.0, 0.0, 16.0];
    let doc_cl = make_doc();
    let tcl = target(&doc_cl);
    run_one(&mut r, &doc_cl, make_batch(tcl, 15, DabBatchKind::Persistent, true, true, 0, 1, clamp_style.clone(), extent), &[wide_dab]);
    let px_cl = canonical_pixels(&mut r);
    let doc_tl = make_doc();
    let ttl = target(&doc_tl);
    run_one(&mut r, &doc_tl, make_batch(ttl, 16, DabBatchKind::Persistent, true, true, 0, 1, tile_style.clone(), extent), &[wide_dab]);
    let px_tl = canonical_pixels(&mut r);
    assert_eq!(pixel_at(&px_cl, extent[0], 64, 52)[3], 0.0, "clamped V holds black edge");
    assert!(pixel_at(&px_tl, extent[0], 64, 52)[3] > 0.9, "repeat_across tiles V across width");

    let mut sharp_clamp = clamp_style.clone();
    sharp_clamp.sharp_grain = true;
    sharp_clamp.grain.as_mut().unwrap().texture = Some(wide_band_id.clone());
    let doc_sc = make_doc();
    let tsc = target(&doc_sc);
    run_one(&mut r, &doc_sc, make_batch(tsc, 19, DabBatchKind::Persistent, true, true, 0, 1, sharp_clamp, extent), &[wide_dab]);
    let px_sc = canonical_pixels(&mut r);
    assert_eq!(pixel_at(&px_sc, extent[0], 64, 52)[3], 0.0, "sharp_grain >256 on FollowsStroke must still clamp V");

    let mut width_narrow = wide_dab;
    width_narrow.previous_contact = [0.0, 0.0, 0.0, 16.0];
    let mut width_broad = wide_dab;
    width_broad.previous_contact = [0.0, 0.0, 0.0, 48.0];
    let doc_wn = make_doc();
    let twn = target(&doc_wn);
    run_one(&mut r, &doc_wn, make_batch(twn, 28, DabBatchKind::Persistent, true, true, 0, 1, tile_style.clone(), extent), &[width_narrow]);
    let px_wn = canonical_pixels(&mut r);
    let doc_wb = make_doc();
    let twb = target(&doc_wb);
    run_one(&mut r, &doc_wb, make_batch(twb, 29, DabBatchKind::Persistent, true, true, 0, 1, tile_style, extent), &[width_broad]);
    let px_wb = canonical_pixels(&mut r);
    assert!(pixel_at(&px_wn, extent[0], 64, 52)[3] > 0.9 && pixel_at(&px_wb, extent[0], 64, 52)[3] == 0.0, "width mapping must rescale V across stroke");

    for placement in [GrainPlacement::CanvasFixed, GrainPlacement::Moving, GrainPlacement::FollowsStroke, GrainPlacement::PerStroke] {
        let mut ps = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        ps.diameter = 48.0;
        ps.grain = Some(contact_grain(band_id.clone(), placement, false));
        let mut d = make_dab([64.0, 64.0], 24.0, [0.2, 0.3, 0.5, 1.0], 1.0, 1.0);
        d.material[0] = 0.9;
        d.contact[1] = 0.04;
        d.previous[1] = if placement == GrainPlacement::Moving { 0.04 } else { 0.0 };
        d.previous_contact = [0.0, 0.0, 0.0, 48.0];
        let doc_p = make_doc();
        let tp = target(&doc_p);
        run_one(&mut r, &doc_p, make_batch(tp, 20 + placement as u64, DabBatchKind::Persistent, true, true, 0, 1, ps, extent), &[d]);
        let px_p = canonical_pixels(&mut r);
        let (dark_y, bright_y) = if placement == GrainPlacement::FollowsStroke { (52, 76) } else { (76, 52) };
        let dark_band_a = pixel_at(&px_p, extent[0], 64, dark_y)[3];
        let bright_band_a = pixel_at(&px_p, extent[0], 64, bright_y)[3];
        if placement == GrainPlacement::PerStroke {
            assert!(dark_band_a > 0.9 && bright_band_a > 0.9, "PerStroke Contact is deferred and must not apply Contact modulation: dark={dark_band_a} bright={bright_band_a}");
        } else {
            assert_eq!(dark_band_a, 0.0, "Contact with {placement:?} must cut dark band");
            assert!(bright_band_a > 0.5, "Contact with {placement:?} must paint bright band");
        }
    }

    let half_tip_id = AssetId::from("test:contact-flat-half-tip");
    let half_tip_bytes = vec![128u8; 64 * 64];
    r.prepare_asset(&half_tip_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &half_tip_bytes }).unwrap();
    let two_band_id = AssetId::from("test:contact-two-band-64-192");
    let mut two_band_bytes = vec![64u8; 64 * 64];
    for y in 32..64usize {
        for x in 0..64usize {
            two_band_bytes[y * 64 + x] = 192;
        }
    }
    r.prepare_asset(&two_band_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &two_band_bytes }).unwrap();

    let expected_plain = |tip: f32, g: f32, d: f32, mode: GrainBlendMode| -> f32 {
        let burn = |a: f32, b: f32| if a >= 1.0 { 1.0 } else if b <= 0.0 { 0.0 } else { 1.0 - ((1.0 - a) / b).min(1.0) };
        let z = match mode {
            GrainBlendMode::Multiply => return tip * (1.0 - d + d * g),
            GrainBlendMode::Subtract => return (tip - (1.0 - g) * d).clamp(0.0, 1.0),
            GrainBlendMode::Height => return (tip * (1.0 + 4.0 * d) - (1.0 - g) * 4.0 * d).clamp(0.0, 1.0),
            GrainBlendMode::LinearHeight => return (tip * (1.0 + 2.0 * d) - (1.0 - g) * d).clamp(0.0, 1.0),
            GrainBlendMode::Outline => {
                let k = d * (1.0 - (2.0 * tip - 1.0).abs()).clamp(0.0, 1.0);
                return (tip * (1.0 - k) + tip * g * k).clamp(0.0, 1.0);
            }
            GrainBlendMode::Burn => burn(tip, g),
            GrainBlendMode::Dodge => if 1.0 - g > tip { tip / (1.0 - g) } else { 1.0 },
            GrainBlendMode::Overlay => if tip < 0.5 { 2.0 * tip * g } else { 1.0 - 2.0 * (1.0 - tip) * (1.0 - g) },
            GrainBlendMode::Darken => tip.min(g),
            GrainBlendMode::HardMix => if tip + g >= 1.0 { 1.0 } else { 0.0 },
            GrainBlendMode::Compare => return if tip >= (1.0 - g) * d { tip } else { tip * (1.0 - d) },
            _ => return tip * (1.0 - d + d * g),
        };
        (tip * (1.0 - d) + z * d).clamp(0.0, 1.0)
    };
    let tip_v = 128.0_f32 / 255.0;
    let g_dark = 64.0_f32 / 255.0;
    let g_bright = 192.0_f32 / 255.0;
    let depth_v = 0.6_f32;
    for mode in [
        GrainBlendMode::Multiply, GrainBlendMode::Subtract, GrainBlendMode::Height,
        GrainBlendMode::LinearHeight, GrainBlendMode::Outline, GrainBlendMode::Burn,
        GrainBlendMode::Dodge, GrainBlendMode::Overlay, GrainBlendMode::Darken,
        GrainBlendMode::HardMix, GrainBlendMode::Compare,
    ] {
        let mut ms = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        ms.diameter = 48.0;
        ms.tip = BrushTip::Mask(half_tip_id.clone());
        ms.grain = Some(BrushGrain {
            texture: Some(two_band_id.clone()),
            depth: depth_v,
            placement: GrainPlacement::FollowsStroke,
            mode,
            start_at_stroke_start: true,
            ..BrushGrain::default()
        });
        let mut d = make_dab([64.0, 64.0], 24.0, [0.2, 0.3, 0.5, 1.0], 1.0, 1.0);
        d.material[0] = depth_v;
        d.previous_contact = [0.0, 0.0, 0.0, 48.0];
        let doc_m = make_doc();
        let tm = target(&doc_m);
        run_one(&mut r, &doc_m, make_batch(tm, 40 + mode as u64, DabBatchKind::Persistent, true, true, 0, 1, ms, extent), &[d]);
        let px_m = canonical_pixels(&mut r);
        let got_dark = pixel_at(&px_m, extent[0], 64, 52)[3];
        let got_bright = pixel_at(&px_m, extent[0], 64, 76)[3];
        let exp_dark = expected_plain(tip_v, g_dark, depth_v, mode);
        let exp_bright = expected_plain(tip_v, g_bright, depth_v, mode);
        assert!((got_dark - exp_dark).abs() < 0.008, "FollowsStroke {mode:?} dark band: got {got_dark}, expected {exp_dark}");
        assert!((got_bright - exp_bright).abs() < 0.008, "FollowsStroke {mode:?} bright band: got {got_bright}, expected {exp_bright}");
    }
}

#[test]
fn contact_ceiling_and_split_job_invariance_dry_and_wet() {
    let extent = [128u32, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let make_doc = || doc_with_color(extent, color);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let clear_doc = |r: &mut WgpuRasterizer, doc: &Document, t: SourceTarget| {
        let empty = doc.target_raster(t).unwrap().clone();
        submit_settled(r, FramePacket { restore_rasters: &[(t, empty)], ..packet(doc.scene(), extent) });
    };
    let run_batch = |r: &mut WgpuRasterizer, doc: &Document, batch: DabBatch, dabs: &[Dab]| {
        submit_settled(r, FramePacket { dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) });
    };

    let valley_id = AssetId::from("test:contact-valley-qtr");
    let valley_bytes = vec![64u8; 64 * 64];
    let white_id = AssetId::from("test:contact-solid-white");
    let white_bytes = vec![255u8; 64 * 64];
    r.prepare_asset(&valley_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &valley_bytes }).unwrap();
    r.prepare_asset(&white_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &white_bytes }).unwrap();

    let b_val = 64.0_f32 / 255.0;
    let streaks = 0.4_f32;
    let expected_top = 1.0 - streaks * (1.0 - b_val);

    for (rule, vary_color) in [
        (BrushAccumulation::Flow, false),
        (BrushAccumulation::Flow, true),
        (BrushAccumulation::Uniform, false),
        (BrushAccumulation::Uniform, true),
        (BrushAccumulation::Capped, false),
        (BrushAccumulation::Capped, true),
    ] {
        let mut style = stamp_style(rule, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        style.diameter = 48.0;
        style.grain = Some(BrushGrain {
            texture: Some(valley_id.clone()),
            placement: GrainPlacement::FollowsStroke,
            mode: GrainBlendMode::Contact,
            interior_streaks: streaks,
            edge_softness: 0.04,
            start_at_stroke_start: true,
            contact_gain: 1.0,
            contact_contrast: 1.0,
            contact_rim_relief: 0.0,
            contact_rim_fade: 0.05,
            ..BrushGrain::default()
        });
        let cap_alpha = if rule == BrushAccumulation::Flow { 1.0 } else { 0.8 };
        let dabs: Vec<Dab> = (0..6).map(|i| {
            let rgb = if vary_color && i % 2 == 1 { [0.8, 0.2, 0.1, cap_alpha] } else { [0.1, 0.3, 0.7, cap_alpha] };
            let mut d = make_dab([64.0, 64.0], 24.0, rgb, 0.65, 1.0);
            d.material[0] = 1.6;
            d.material[3] = streaks;
            d.contact[1] = 0.04;
            d.previous_contact = [0.0, 0.0, 0.0, 48.0];
            d
        }).collect();

        let doc_whole = make_doc();
        let tw = target(&doc_whole);
        clear_doc(&mut r, &doc_whole, tw);
        run_batch(&mut r, &doc_whole, make_batch(tw, 100, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent), &dabs);
        let px_whole = canonical_pixels(&mut r);

        let doc_split = make_doc();
        let ts = target(&doc_split);
        clear_doc(&mut r, &doc_split, ts);
        for (i, &dab) in dabs.iter().enumerate() {
            let batch = make_batch(ts, 101, DabBatchKind::Persistent, i == 0, i + 1 == dabs.len(), 0, 1, style.clone(), extent);
            run_batch(&mut r, &doc_split, batch, &[dab]);
        }
        let px_split = canonical_pixels(&mut r);

        let target_cap = cap_alpha * expected_top;
        let center_w = pixel_at(&px_whole, extent[0], 64, 64)[3];
        let center_s = pixel_at(&px_split, extent[0], 64, 64)[3];
        assert!((center_w - target_cap).abs() < 0.03, "{rule:?} vary={vary_color}: whole {center_w} expected ~{target_cap}");
        assert!(center_w <= target_cap + 0.01, "{rule:?} vary={vary_color}: must stay <= cap*top ({target_cap}), got {center_w}");
        assert!((center_w - center_s).abs() < 0.015, "{rule:?} vary={vary_color}: whole {center_w} vs split {center_s}");
    }

    let mut repaint_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    repaint_style.diameter = 48.0;
    repaint_style.grain = Some(BrushGrain {
        texture: Some(white_id.clone()),
        placement: GrainPlacement::FollowsStroke,
        mode: GrainBlendMode::Contact,
        interior_streaks: streaks,
        edge_softness: 0.04,
        start_at_stroke_start: true,
        contact_rim_relief: 0.0,
        contact_rim_fade: 0.05,
        ..BrushGrain::default()
    });
    let mut red = make_dab([64.0, 64.0], 24.0, [0.9, 0.05, 0.05, 1.0], 1.0, 1.0);
    red.material[0] = 1.6;
    red.material[3] = streaks;
    red.contact[1] = 0.04;
    red.previous_contact = [0.0, 0.0, 0.0, 48.0];
    let mut blue = red;
    blue.color_rgba_linear = [0.05, 0.1, 0.9, 1.0];
    let doc_rp = make_doc();
    let trp = target(&doc_rp);
    clear_doc(&mut r, &doc_rp, trp);
    run_batch(&mut r, &doc_rp, make_batch(trp, 110, DabBatchKind::Persistent, true, true, 0, 2, repaint_style, extent), &[red, blue]);
    let rp = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);
    assert!(rp[2] > 0.8 && rp[0] < 0.15, "top == 1.0 must preserve ordinary Flow repaint: {rp:?}");

    let mut wet_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    wet_style.diameter = 48.0;
    wet_style.wet_mix = layer_core::BrushWetMix {
        amount_of_paint: 1.0,
        density: 1.0,
        charge: 1.0,
        attack: 1.0,
        pull: 0.15,
        ..Default::default()
    };
    wet_style.grain = Some(BrushGrain {
        texture: Some(valley_id.clone()),
        placement: GrainPlacement::FollowsStroke,
        mode: GrainBlendMode::Contact,
        interior_streaks: 0.35,
        edge_softness: 0.04,
        start_at_stroke_start: true,
        contact_rim_relief: 0.0,
        contact_rim_fade: 0.05,
        ..BrushGrain::default()
    });
    let wet_dabs: Vec<Dab> = (0..6).map(|i| {
        let mut d = make_dab([48.0 + i as f32 * 4.0, 64.0], 24.0, [0.1, 0.4, 0.7, 1.0], 0.8, 1.0);
        d.material[0] = 1.6;
        d.material[3] = 0.35;
        d.contact[1] = 0.04;
        d.contact[2] = i as f32 * 0.1;
        d.previous_contact = [0.0, 0.0, 0.0, 48.0];
        d
    }).collect();
    let doc_ww = make_doc();
    let tww = target(&doc_ww);
    clear_doc(&mut r, &doc_ww, tww);
    run_batch(&mut r, &doc_ww, make_batch(tww, 120, DabBatchKind::Persistent, true, true, 0, wet_dabs.len() as u32, wet_style.clone(), extent), &wet_dabs);
    let px_ww = canonical_pixels(&mut r);

    let doc_ws = make_doc();
    let tws = target(&doc_ws);
    clear_doc(&mut r, &doc_ws, tws);
    for (i, &dab) in wet_dabs.iter().enumerate() {
        let batch = make_batch(tws, 121, DabBatchKind::Persistent, i == 0, i + 1 == wet_dabs.len(), 0, 1, wet_style.clone(), extent);
        run_batch(&mut r, &doc_ws, batch, &[dab]);
    }
    let px_ws = canonical_pixels(&mut r);
    let wet_top = 1.0 - 0.35 * (1.0 - b_val);
    let wc_w = pixel_at(&px_ww, extent[0], 58, 64)[3];
    let wc_s = pixel_at(&px_ws, extent[0], 58, 64)[3];
    assert!(wc_w <= wet_top + 0.02 && wc_w > 0.4, "wet ceiling expected <= {wet_top}, got {wc_w}");
    assert!((wc_w - wc_s).abs() < 0.02, "wet whole {wc_w} vs split {wc_s}");

    let almost_white_id = AssetId::from("test:contact-almost-white-254");
    let almost_white_bytes = vec![254u8; 64 * 64];
    r.prepare_asset(&almost_white_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &almost_white_bytes }).unwrap();

    for opaque_ground in [false, true] {
        for (tex_id, b_byte, streaks_v) in [
            (&almost_white_id, 254u8, 0.4_f32),
            (&white_id, 255u8, 0.4_f32),
            (&white_id, 255u8, 0.0_f32),
        ] {
            let mut capped = wet_style.clone();
            capped.rendering.accumulation = BrushAccumulation::Capped;
            capped.grain = Some(BrushGrain {
                texture: Some(tex_id.clone()),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                interior_streaks: streaks_v,
                edge_softness: 0.04,
                start_at_stroke_start: true,
                contact_gain: 1.0,
                contact_contrast: 1.0,
                contact_rim_relief: 0.0,
                contact_rim_fade: 0.05,
                ..BrushGrain::default()
            });
            let cap_v = 0.4_f32;
            let expected_amt = cap_v * (1.0 - streaks_v * (1.0 - f32::from(b_byte) / 255.0));
            let mk = |rgba: [f32; 4], flow: f32| {
                let mut d = make_dab([64.0, 64.0], 24.0, rgba, flow, 1.0);
                d.material[0] = 1.6;
                d.material[3] = streaks_v;
                d.contact[1] = 0.04;
                d.previous_contact = [0.0, 0.0, 0.0, 48.0];
                d
            };
            let hit1 = mk([0.1, 0.25, 0.85, cap_v], 1.0);
            let doc_c = make_doc();
            let tc = target(&doc_c);
            clear_doc(&mut r, &doc_c, tc);
            if opaque_ground {
                let gstyle = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
                run_batch(&mut r, &doc_c, make_batch(tc, 150, DabBatchKind::Persistent, true, true, 0, 1, gstyle, extent), &[make_dab([64.0, 64.0], 60.0, [0.9, 0.85, 0.75, 1.0], 1.0, 1.0)]);
            }
            run_batch(&mut r, &doc_c, make_batch(tc, 151, DabBatchKind::Persistent, true, true, 0, 1, capped.clone(), extent), &[hit1]);
            let px1 = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);
            if !opaque_ground {
                assert!((px1[3] - expected_amt).abs() < 0.01, "wet Contact Capped clear B={b_byte} streaks={streaks_v}: got {} expected {expected_amt}", px1[3]);
                assert!(px1[2] > px1[0] + 0.15, "wet Contact Capped clear blue colour: {px1:?}");
            } else {
                assert!((px1[3] - 1.0).abs() < 0.01);
                assert!(px1[0] > 0.3 && px1[0] < 0.75 && px1[2] > 0.7, "wet Contact Capped opaque mix at cap {expected_amt}: {px1:?}");
            }

            let prior_low = mk([0.85, 0.1, 0.1, 0.2], 1.0);
            let second_blue = mk([0.1, 0.2, 0.85, cap_v], 1.0);
            let doc_wh = make_doc();
            let twh = target(&doc_wh);
            clear_doc(&mut r, &doc_wh, twh);
            if opaque_ground {
                let gstyle = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
                run_batch(&mut r, &doc_wh, make_batch(twh, 152, DabBatchKind::Persistent, true, true, 0, 1, gstyle, extent), &[make_dab([64.0, 64.0], 60.0, [0.9, 0.85, 0.75, 1.0], 1.0, 1.0)]);
            }
            run_batch(&mut r, &doc_wh, make_batch(twh, 153, DabBatchKind::Persistent, true, true, 0, 2, capped.clone(), extent), &[prior_low, second_blue]);
            let px_wh = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);

            let doc_sp = make_doc();
            let tsp = target(&doc_sp);
            clear_doc(&mut r, &doc_sp, tsp);
            if opaque_ground {
                let gstyle = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
                run_batch(&mut r, &doc_sp, make_batch(tsp, 154, DabBatchKind::Persistent, true, true, 0, 1, gstyle, extent), &[make_dab([64.0, 64.0], 60.0, [0.9, 0.85, 0.75, 1.0], 1.0, 1.0)]);
            }
            run_batch(&mut r, &doc_sp, make_batch(tsp, 155, DabBatchKind::Persistent, true, false, 0, 1, capped.clone(), extent), &[prior_low]);
            run_batch(&mut r, &doc_sp, make_batch(tsp, 155, DabBatchKind::Persistent, false, true, 0, 1, capped.clone(), extent), &[second_blue]);
            let px_sp = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);
            for ch in 0..4 {
                assert!((px_wh[ch] - px_sp[ch]).abs() < 0.015, "wet Contact Capped whole vs split ch={ch} opaque={opaque_ground} B={b_byte}: wh={px_wh:?} sp={px_sp:?}");
            }
            if !opaque_ground {
                assert!((px_wh[3] - expected_amt).abs() < 0.01, "prior 0.2 topped to {expected_amt}: {px_wh:?}");
            }
            let prior_above = mk([0.85, 0.1, 0.1, 0.6], 1.0);
            let doc_ab = make_doc();
            let tab = target(&doc_ab);
            clear_doc(&mut r, &doc_ab, tab);
            run_batch(&mut r, &doc_ab, make_batch(tab, 156, DabBatchKind::Persistent, true, true, 0, 2, capped, extent), &[prior_above, second_blue]);
            let px_ab = pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64);
            assert!(px_ab[0] > px_ab[2] + 0.3 && (px_ab[3] - 0.6 * (1.0 - streaks_v * (1.0 - f32::from(b_byte) / 255.0))).abs() < 0.01, "prior > cap must stay red and untouched: {px_ab:?}");
        }
    }

    let mut legacy_capped = wet_style.clone();
    legacy_capped.rendering.accumulation = BrushAccumulation::Capped;
    legacy_capped.grain = Some(BrushGrain {
        texture: Some(white_id.clone()), depth: 1.0, placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply, ..BrushGrain::default()
    });
    let mut legacy_dab = make_dab([64.0, 64.0], 24.0, [0.1, 0.25, 0.85, 0.4], 1.0, 1.0);
    legacy_dab.material[0] = 1.0;
    let doc_lc = make_doc();
    let tlc = target(&doc_lc);
    clear_doc(&mut r, &doc_lc, tlc);
    run_batch(&mut r, &doc_lc, make_batch(tlc, 159, DabBatchKind::Persistent, true, true, 0, 1, legacy_capped, extent), &[legacy_dab]);
    assert!(pixel_at(&canonical_pixels(&mut r), extent[0], 64, 64)[3] > 0.9, "legacy wet Capped keeps parent Flow fallback");

    for opaque_ground in [false, true] {
        let mut results = Vec::new();
        for b_ceiling in [0.0_f32, 0.002_f32, 0.02_f32, 0.06_f32] {
            let doc_c = make_doc();
            let tc = target(&doc_c);
            clear_doc(&mut r, &doc_c, tc);
            if opaque_ground {
                let gstyle = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
                let gdab = make_dab([64.0, 64.0], 60.0, [0.9, 0.85, 0.75, 1.0], 1.0, 1.0);
                run_batch(&mut r, &doc_c, make_batch(tc, 130, DabBatchKind::Persistent, true, true, 0, 1, gstyle, extent), &[gdab]);
            }
            let mut st = wet_style.clone();
            st.grain.as_mut().unwrap().interior_streaks = b_ceiling;
            let pass = |color: [f32; 4], vertical: bool| -> Vec<Dab> {
                (0..8).map(|i| {
                    let pos = if vertical { [64.0, 36.0 + i as f32 * 8.0] } else { [36.0 + i as f32 * 8.0, 64.0] };
                    let mut d = make_dab(pos, 20.0, color, 0.85, 1.0);
                    d.material[0] = 1.6;
                    d.material[3] = b_ceiling;
                    d.contact[1] = 0.04;
                    d.contact[2] = i as f32 * 0.2;
                    d.previous_contact = [0.0, 0.0, if vertical { std::f32::consts::FRAC_PI_2 } else { 0.0 }, 48.0];
                    d
                }).collect()
            };
            let first = pass([0.85, 0.1, 0.1, 1.0], false);
            let second = pass([0.1, 0.2, 0.85, 1.0], true);
            run_batch(&mut r, &doc_c, make_batch(tc, 131, DabBatchKind::Persistent, true, true, 0, first.len() as u32, st.clone(), extent), &first);
            run_batch(&mut r, &doc_c, make_batch(tc, 132, DabBatchKind::Persistent, true, true, 0, second.len() as u32, st, extent), &second);
            let px = canonical_pixels(&mut r);
            results.push((b_ceiling, pixel_at(&px, extent[0], 64, 64), pixel_at(&px, extent[0], 64, 88)));
        }
        for &(b_ceiling, cross, carry) in &results {
            assert!(cross[2] > 0.4, "second stroke deposits blue at crossing (opaque={opaque_ground}, b={b_ceiling}): {cross:?}");
            assert!(carry[0] > 0.01, "wet pickup carries red past crossing (opaque={opaque_ground}, b={b_ceiling}): {carry:?}");
            if !opaque_ground && b_ceiling > 0.0 {
                let cap_b = 1.0 - b_ceiling * (1.0 - b_val);
                assert!(carry[3] <= cap_b + 0.004, "clear ground groove cap held tightly at b={b_ceiling} (cap={cap_b}): {carry:?}");
            }
        }
        if !opaque_ground {
            assert!(results[0].2[3] > results[2].2[3] + 0.008 && results[2].2[3] > results[3].2[3] + 0.015);
        }

        let mut same_stroke_cross = Vec::new();
        for b_ceiling in [0.0_f32, 0.002_f32, 0.02_f32, 0.06_f32] {
            let doc_ss = make_doc();
            let tss = target(&doc_ss);
            clear_doc(&mut r, &doc_ss, tss);
            if opaque_ground {
                let gstyle = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
                let gdab = make_dab([64.0, 64.0], 60.0, [0.9, 0.85, 0.75, 1.0], 1.0, 1.0);
                run_batch(&mut r, &doc_ss, make_batch(tss, 140, DabBatchKind::Persistent, true, true, 0, 1, gstyle, extent), &[gdab]);
            }
            let mut st = wet_style.clone();
            st.grain.as_mut().unwrap().interior_streaks = b_ceiling;
            let mut combined = Vec::new();
            for i in 0..8 {
                let mut d = make_dab([48.0 + i as f32 * 4.0, 64.0], 20.0, [0.85, 0.1, 0.1, 1.0], 1.0, 1.0);
                d.material[0] = 1.6;
                d.material[3] = b_ceiling;
                d.contact[1] = 0.04;
                d.contact[2] = i as f32 * 0.15;
                d.previous_contact = [0.0, 0.0, 0.0, 48.0];
                combined.push(d);
            }
            for i in 0..8 {
                let mut d = make_dab([64.0, 44.0 + i as f32 * 7.0], 20.0, [0.1, 0.2, 0.85, 1.0], 1.0, 1.0);
                d.material[0] = 1.6;
                d.material[3] = b_ceiling;
                d.contact[1] = 0.04;
                d.contact[2] = (8 + i) as f32 * 0.15;
                d.previous_contact = [0.0, 0.0, std::f32::consts::FRAC_PI_2, 48.0];
                combined.push(d);
            }
            run_batch(&mut r, &doc_ss, make_batch(tss, 141, DabBatchKind::Persistent, true, true, 0, combined.len() as u32, st, extent), &combined);
            let px = canonical_pixels(&mut r);
            same_stroke_cross.push((b_ceiling, pixel_at(&px, extent[0], 64, 64), pixel_at(&px, extent[0], 64, 92)));
        }
        let (_, ss_cross_0, _) = same_stroke_cross[0];
        assert!(ss_cross_0[2] > ss_cross_0[0] + 0.3, "b=0 same-stroke second pigment repaints full groove (opaque={opaque_ground}): {ss_cross_0:?}");
        for &(b_ceiling, cross, carry) in &same_stroke_cross[1..] {
            assert!(cross[0] > cross[2] + 0.3, "same-stroke filled groove at b={b_ceiling} (opaque={opaque_ground}) must reject blue and stay red: {cross:?}");
            if !opaque_ground {
                let cap_b = 1.0 - b_ceiling * (1.0 - b_val);
                assert!((cross[3] - cap_b).abs() <= 0.004, "same-stroke b={b_ceiling} ceiling held tightly (cap={cap_b}): {cross:?}");
            }
            assert!(carry[2] > 0.3, "same-stroke second pigment paints fresh groove past crossing at b={b_ceiling}: {carry:?}");
        }
    }
}

#[test]
fn contact_display_preview_fit_zoom_does_not_double_apply_ceiling() {
    let extent = [2048u32, 1024];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let full_view = crate::test_support::view(extent);
    let mut fit_view = crate::test_support::view([1024, 512]);
    fit_view.document_to_surface = [0.5, 0.0, 0.0, 0.5, 0.0, 0.0];

    let valley_id = AssetId::from("test:fit-preview-valley");
    let valley_bytes = vec![64u8; 64 * 64];
    let b_val = 64.0_f32 / 255.0;
    let streaks = 0.4_f32;
    let expected_top = 1.0 - streaks * (1.0 - b_val);

    let make_contact_dab = |pos: [f32; 2], rgb: [f32; 4], dab_streaks: f32| {
        let mut d = make_dab(pos, 180.0, rgb, 1.0, 1.0);
        d.material[0] = 1.6;
        d.material[3] = dab_streaks;
        d.contact[1] = 0.04;
        d.previous_contact = [0.0, 0.0, 0.0, 360.0];
        d
    };

    for (label, rule, base_streaks, ceiling_mapped, commit_streaks, preview_streaks, vary_rgb, expect_shift) in [
        ("flow-fractional", BrushAccumulation::Flow, streaks, false, streaks, streaks, false, 0u32),
        ("flow-fractional-color-sdr", BrushAccumulation::Flow, streaks, false, streaks, streaks, true, 0u32),
        ("flow-zero-to-positive-mapped", BrushAccumulation::Flow, 0.0, true, 0.0, streaks, false, 0u32),
        ("max-fractional", BrushAccumulation::Max, streaks, false, streaks, streaks, false, 1u32),
        ("flow-ordinary-top1", BrushAccumulation::Flow, 0.0, false, 0.0, 0.0, false, 1u32),
    ] {
        for (view_name, view) in [("fit-0.5x", fit_view), ("native-1x", full_view)] {
            let doc = doc_with_color(extent, color);
            let tid = target(&doc);
            let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
            r.prepare_asset(&valley_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &valley_bytes }).unwrap();

            let mut style = stamp_style(rule, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            style.diameter = 360.0;
            style.grain_ceiling_mapped = ceiling_mapped;
            style.grain = Some(BrushGrain {
                texture: Some(valley_id.clone()),
                placement: GrainPlacement::FollowsStroke,
                mode: GrainBlendMode::Contact,
                interior_streaks: base_streaks,
                edge_softness: 0.04,
                start_at_stroke_start: true,
                contact_gain: 1.0,
                contact_contrast: 1.0,
                contact_rim_relief: 0.0,
                contact_rim_fade: 0.05,
                ..BrushGrain::default()
            });

            let committed = if vary_rgb {
                vec![
                    make_contact_dab([400.0, 420.0], [0.9, 0.15, 0.15, 1.0], commit_streaks),
                    make_contact_dab([420.0, 420.0], [0.15, 0.25, 0.9, 1.0], commit_streaks),
                ]
            } else {
                vec![make_contact_dab([420.0, 420.0], [0.9, 0.15, 0.15, 1.0], commit_streaks)]
            };
            let predicted = [make_contact_dab(
                [480.0, 420.0],
                if vary_rgb { [0.15, 0.85, 0.2, 1.0] } else { [0.9, 0.15, 0.15, 1.0] },
                preview_streaks,
            )];

            submit_ready(
                &mut r,
                FramePacket {
                    view,
                    dabs: &committed,
                    dab_batches: &[make_batch(tid, 300, DabBatchKind::Persistent, true, false, 0, committed.len() as u32, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            ).unwrap();
            let before = r.readback_srgb_rgba8().unwrap();

            submit_ready(
                &mut r,
                FramePacket {
                    view,
                    dabs: &predicted,
                    dab_batches: &[make_batch(tid, 300, DabBatchKind::Preview, false, false, 0, 1, style.clone(), extent)],
                    ..packet(doc.scene(), extent)
                },
            ).unwrap();
            let want_shift = if view_name == "fit-0.5x" { expect_shift } else { 0 };
            assert_eq!(r.stamp.active_display_preview_shift(), want_shift, "{label} {view_name}");
            let during = r.readback_srgb_rgba8().unwrap();
            let overlap_a = f32::from(rgba8_at(&during, extent[0], 450, 420)[3]) / 255.0;
            if label.starts_with("flow-fractional") {
                assert!(
                    (overlap_a - expected_top).abs() <= 0.02,
                    "{label} {view_name}: overlap must hold single ceiling ~{expected_top:.3}, got {overlap_a:.3}"
                );
            } else {
                assert!(overlap_a > 0.9, "{label} {view_name}: expected full overlap, got {overlap_a:.3}");
            }

            submit_ready(
                &mut r,
                FramePacket {
                    view,
                    dabs: &[],
                    dab_batches: &[],
                    ..packet(doc.scene(), extent)
                },
            ).unwrap();
            assert_eq!(r.stamp.active_display_preview_shift(), 0);
            assert_eq!(r.readback_srgb_rgba8().unwrap(), before, "{label} {view_name}: lift must restore committed pixels");

            submit_settled(
                &mut r,
                FramePacket {
                    view,
                    dabs: &[],
                    dab_batches: &[make_batch(tid, 300, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
                    ..packet(doc.scene(), extent)
                },
            );
        }
    }
}

#[test]
fn follows_stroke_swatch_non_square_wet_scale_and_seeded_phase() {
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let stripe_id = AssetId::from("test:swatch-stripe-u");
    let mut stripe_bytes = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 32..64usize {
            stripe_bytes[y * 64 + x] = 255;
        }
    }
    r.prepare_asset(&stripe_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &stripe_bytes }).unwrap();

    let mut style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    style.diameter = 32.0;
    style.wet_mix = layer_core::BrushWetMix {
        amount_of_paint: 1.0, density: 1.0, charge: 1.0, attack: 1.0, pull: 0.15, ..Default::default()
    };
    style.grain = Some(BrushGrain {
        texture: Some(stripe_id.clone()),
        placement: GrainPlacement::FollowsStroke,
        mode: GrainBlendMode::Contact,
        repeat_length: 4.0,
        texture_width: 1.0,
        start_at_stroke_start: true,
        edge_softness: 0.02,
        contact_gain: 1.0,
        contact_contrast: 1.0,
        contact_rim_relief: 0.0,
        contact_rim_fade: 0.05,
        ..BrushGrain::default()
    });
    let dabs: Vec<Dab> = (0..12).map(|i| {
        let x = 16.0 + i as f32 * 8.0;
        let mut d = make_dab([x, 32.0], 16.0, [0.1, 0.2, 0.6, 1.0], 1.0, 1.0);
        d.material[0] = 0.9;
        d.contact[1] = 0.02;
        d.contact[2] = (x - 16.0) / 32.0;
        d.previous_contact = [0.0, 0.0, 0.0, 32.0];
        d
    }).collect();

    let sq = stamp_preview_readback(&mut r, BrushStampRequest {
        style: style.clone(), dabs: dabs.clone(),
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
        shape_strength: None, size: [128, 64], colored_ground: None,
        pad: false,
    }, 401);
    let nonsq = stamp_preview_readback(&mut r, BrushStampRequest {
        style: style.clone(), dabs: dabs.clone(),
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
        shape_strength: None, size: [256, 64], colored_ground: None,
        pad: false,
    }, 402);
    let sq_left = sq.bytes[(32 * sq.stride + 40) as usize];
    let sq_right = sq.bytes[(32 * sq.stride + 96) as usize];
    let nsq_left = nonsq.bytes[(32 * nonsq.stride + 80) as usize];
    let nsq_right = nonsq.bytes[(32 * nonsq.stride + 192) as usize];
    assert_eq!(sq_left, 0);
    assert!(sq_right > 200, "square wet swatch U>0.5 must paint: {sq_right}");
    assert_eq!(nsq_left, 0, "non-square sx=2 sy=1 wet swatch must keep U<0.5 empty at matching doc x");
    assert!(nsq_right > 200, "non-square sx=2 sy=1 wet swatch must paint U>0.5 at matching doc x: {nsq_right}");

    let diag_id = AssetId::from("test:swatch-diag-uv");
    let mut diag_bytes = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 0..64usize {
            diag_bytes[y * 64 + x] = if (x + y) % 64 >= 32 { 255 } else { 0 };
        }
    }
    r.prepare_asset(&diag_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &diag_bytes }).unwrap();

    for (seed_opt, live_id, tex_id, req_base) in [
        (None, 1u64, &stripe_id, 403u64),
        (Some(77u64), 77u64, &diag_id, 410u64),
    ] {
        let mut seeded = style.clone();
        seeded.grain.as_mut().unwrap().texture = Some(tex_id.clone());
        seeded.grain.as_mut().unwrap().start_at_stroke_start = false;
        seeded.grain_seed = seed_opt;
        let mut dry_seeded = seeded.clone();
        dry_seeded.wet_mix = Default::default();
        let dry_sw = stamp_preview_readback(&mut r, BrushStampRequest {
            style: dry_seeded.clone(), dabs: dabs.clone(),
            bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
            shape_strength: None, size: [128, 64], colored_ground: None,
            pad: false,
        }, req_base);
        let wet_sw = stamp_preview_readback(&mut r, BrushStampRequest {
            style: seeded, dabs: dabs.clone(),
            bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
            shape_strength: None, size: [128, 64], colored_ground: None,
            pad: false,
        }, req_base + 1);
        let doc_live = doc_with_color([128, 64], color);
        let tlive = target(&doc_live);
        let empty = doc_live.target_raster(tlive).unwrap().clone();
        submit_settled(&mut r, FramePacket { restore_rasters: &[(tlive, empty)], ..packet(doc_live.scene(), [128, 64]) });
        submit_settled(&mut r, FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tlive, live_id, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, dry_seeded, [128, 64])],
            ..packet(doc_live.scene(), [128, 64])
        });
        let live_px = canonical_pixels(&mut r);
        for y in [26usize, 32, 38] {
            for x in (20..104usize).step_by(4) {
                let live_a = pixel_at(&live_px, 128, x as u32, y as u32)[3];
                if (live_a - 0.5).abs() < 0.25 { continue; }
                let live_on = live_a > 0.5;
                let dry_on = dry_sw.bytes[y * dry_sw.stride as usize + x] > 127;
                let wet_on = wet_sw.bytes[y * wet_sw.stride as usize + x] > 127;
                assert_eq!(dry_on, live_on, "dry swatch seed={seed_opt:?} mismatch vs live StrokeId({live_id}) at ({x},{y})");
                assert_eq!(wet_on, live_on, "wet swatch seed={seed_opt:?} mismatch vs live StrokeId({live_id}) at ({x},{y})");
            }
        }
    }

    let mut legacy_sw_none = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    legacy_sw_none.diameter = 32.0;
    legacy_sw_none.grain = Some(BrushGrain {
        texture: Some(diag_id.clone()), depth: 1.0, placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Multiply, offset_jitter: true, ..BrushGrain::default()
    });
    legacy_sw_none.grain_seed = None;
    let mut legacy_sw_seeded = legacy_sw_none.clone();
    legacy_sw_seeded.grain_seed = Some(77);
    let legacy_dabs: Vec<Dab> = dabs.iter().map(|d| { let mut c = *d; c.material[0] = 1.0; c }).collect();
    let sw_none = stamp_preview_readback(&mut r, BrushStampRequest {
        style: legacy_sw_none, dabs: legacy_dabs.clone(),
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
        shape_strength: None, size: [128, 64], colored_ground: None,
        pad: false,
    }, 420);
    let sw_seed = stamp_preview_readback(&mut r, BrushStampRequest {
        style: legacy_sw_seeded, dabs: legacy_dabs,
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 64.0 } },
        shape_strength: None, size: [128, 64], colored_ground: None,
        pad: false,
    }, 421);
    assert_eq!(sw_none.bytes, sw_seed.bytes, "non-Follows swatch must pass None seed and preserve old jitter behaviour");
}

#[test]
fn ordered_wet_mode_phase_disabled_combinations_and_subpixel_shimmer() {
    let extent = [128u32, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let make_doc = || doc_with_color(extent, color);
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let clear_doc = |r: &mut WgpuRasterizer, doc: &Document, t: SourceTarget| {
        let empty = doc.target_raster(t).unwrap().clone();
        submit_settled(r, FramePacket { restore_rasters: &[(t, empty)], ..packet(doc.scene(), extent) });
    };
    let run_batch = |r: &mut WgpuRasterizer, doc: &Document, batch: DabBatch, dabs: &[Dab]| {
        submit_settled(r, FramePacket { dabs, dab_batches: &[batch], ..packet(doc.scene(), extent) });
    };

    let half_x_id = AssetId::from("test:ord-wet-half-x");
    let mut half_x = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 32..64usize {
            half_x[y * 64 + x] = 255;
        }
    }
    let const_35_id = AssetId::from("test:ord-wet-const-35");
    let const_35 = vec![89u8; 64 * 64];
    let const_ff_id = AssetId::from("test:ord-wet-const-ff");
    let const_ff = vec![255u8; 64 * 64];
    let flat_tip_id = AssetId::from("test:ord-wet-flat-40-tip");
    let flat_tip = vec![102u8; 64 * 64];
    let full_tip_id = AssetId::from("test:ord-wet-full-tip");
    let full_tip = vec![255u8; 64 * 64];
    for (id, bytes) in [
        (&half_x_id, &half_x), (&const_35_id, &const_35), (&const_ff_id, &const_ff),
        (&flat_tip_id, &flat_tip), (&full_tip_id, &full_tip),
    ] {
        r.prepare_asset(id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes }).unwrap();
    }

    let wet_ordered_base = |mode: GrainBlendMode, placement: GrainPlacement, tex: AssetId, tip: AssetId, depth: f32| {
        let mut s = ordered_tip::ordered(BrushAccumulation::Flow);
        s.diameter = 48.0;
        s.tip = BrushTip::Mask(tip);
        s.wet_mix = layer_core::BrushWetMix {
            amount_of_paint: 1.0, density: 1.0, charge: 1.0, attack: 1.0, pull: 0.15, ..Default::default()
        };
        s.grain = Some(BrushGrain { texture: Some(tex), depth, placement, mode, scale: 1.0, ..BrushGrain::default() });
        s
    };

    let phase_style = wet_ordered_base(GrainBlendMode::Multiply, GrainPlacement::Moving, half_x_id.clone(), full_tip_id.clone(), 1.0);
    let ord_period = layer_core::ordered_grain_base(1.0).0 * 0.25;
    let mut pd0 = make_dab([64.0, 64.0], 24.0, [0.1, 0.2, 0.8, 1.0], 1.0, 1.0);
    pd0.material[0] = 1.0;
    pd0.previous = [0.0, ord_period * 0.5, 0.0, 0.0];
    pd0.previous_contact = [0.0, 0.0, 0.0, 0.25];
    let mut pd1 = pd0;
    pd1.center = Point { x: 64.0, y: 64.0 };
    let doc_ph = make_doc();
    let tph = target(&doc_ph);
    clear_doc(&mut r, &doc_ph, tph);
    run_batch(&mut r, &doc_ph, make_batch(tph, 501, DabBatchKind::Persistent, true, true, 0, 2, phase_style.clone(), extent), &[pd0, pd1]);
    let px_ph = canonical_pixels(&mut r);
    let doc_phs = make_doc();
    let tphs = target(&doc_phs);
    clear_doc(&mut r, &doc_phs, tphs);
    run_batch(&mut r, &doc_phs, make_batch(tphs, 502, DabBatchKind::Persistent, true, false, 0, 1, phase_style.clone(), extent), &[pd0]);
    run_batch(&mut r, &doc_phs, make_batch(tphs, 502, DabBatchKind::Persistent, false, true, 0, 1, phase_style.clone(), extent), &[pd1]);
    let px_phs = canonical_pixels(&mut r);
    let strip_ph = stamp_preview_readback(&mut r, BrushStampRequest {
        style: phase_style.clone(), dabs: vec![pd0, pd1],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 503);
    let strip_alpha = |img: &layer_render::ReadbackImage, x: usize, y: usize| -> u8 {
        if img.stride >= img.width * 4 {
            img.bytes[y * img.stride as usize + x * 4 + 3]
        } else {
            img.bytes[y * img.stride as usize + x]
        }
    };
    assert!(pixel_at(&px_ph, 128, 56, 64)[3] == 0.0 && pixel_at(&px_ph, 128, 72, 64)[3] > 0.8, "ordered wet Multiply must keep fade.xy half-period offset");
    assert!(pixel_at(&px_phs, 128, 56, 64)[3] == 0.0 && pixel_at(&px_phs, 128, 72, 64)[3] > 0.8, "ordered wet split phase mismatch");
    assert!(strip_alpha(&strip_ph, 56, 64) == 0 && strip_alpha(&strip_ph, 72, 64) > 200, "ordered wet strip phase mismatch");

    let mut dry_phase_style = phase_style;
    dry_phase_style.wet_mix = Default::default();
    let doc_dph = make_doc();
    let tdph = target(&doc_dph);
    clear_doc(&mut r, &doc_dph, tdph);
    run_batch(&mut r, &doc_dph, make_batch(tdph, 504, DabBatchKind::Persistent, true, true, 0, 1, dry_phase_style.clone(), extent), &[pd0]);
    let px_dph = canonical_pixels(&mut r);
    assert!(pixel_at(&px_dph, 128, 56, 64)[3] == 0.0 && pixel_at(&px_dph, 128, 72, 64)[3] > 0.8, "ordered dry Multiply must keep fade.xy half-period offset");
    let dry_ord_sw = stamp_preview_readback(&mut r, BrushStampRequest {
        style: dry_phase_style.clone(), dabs: vec![pd0],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 505);
    assert!(strip_alpha(&dry_ord_sw, 56, 64) == 0 && strip_alpha(&dry_ord_sw, 72, 64) > 200, "ordered dry swatch must keep fade.xy offset");
    let dry_strip = stamp_preview_readback(&mut r, BrushStampRequest {
        style: dry_phase_style, dabs: vec![pd0],
        bounds: Rect { min: Point { x: 1.0, y: 0.0 }, max: Point { x: 129.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 506);
    assert!(strip_alpha(&dry_strip, 55, 64) == 0 && strip_alpha(&dry_strip, 71, 64) > 200, "ordered dry strip preview must keep fade.xy offset");

    let height_style = wet_ordered_base(GrainBlendMode::Height, GrainPlacement::CanvasFixed, const_35_id.clone(), flat_tip_id.clone(), 0.1);
    let mut hd = make_dab([64.0, 64.0], 24.0, [0.1, 0.2, 0.8, 1.0], 1.0, 1.0);
    hd.material[0] = 0.1;
    let expected_ord_h = (12.0_f32 * (102.0 / 255.0) * 0.1 - (89.0 / 255.0)).clamp(0.0, 1.0);
    let doc_h = make_doc();
    let th = target(&doc_h);
    clear_doc(&mut r, &doc_h, th);
    run_batch(&mut r, &doc_h, make_batch(th, 510, DabBatchKind::Persistent, true, true, 0, 1, height_style.clone(), extent), &[hd]);
    let ah = pixel_at(&canonical_pixels(&mut r), 128, 64, 64)[3];
    let doc_hs = make_doc();
    let ths = target(&doc_hs);
    clear_doc(&mut r, &doc_hs, ths);
    run_batch(&mut r, &doc_hs, make_batch(ths, 511, DabBatchKind::Persistent, true, false, 0, 1, height_style.clone(), extent), &[hd]);
    run_batch(&mut r, &doc_hs, make_batch(ths, 511, DabBatchKind::Persistent, false, true, 0, 0, height_style.clone(), extent), &[]);
    let ahs = pixel_at(&canonical_pixels(&mut r), 128, 64, 64)[3];
    let strip_h = stamp_preview_readback(&mut r, BrushStampRequest {
        style: height_style.clone(), dabs: vec![hd],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 512);
    let ah_strip = f32::from(strip_h.bytes[64 * strip_h.stride as usize + 64]) / 255.0;
    assert!((ah - expected_ord_h).abs() < 0.02, "ordered wet Height committed {ah} expected ordered {expected_ord_h} (not native 0.30)");
    assert!((ahs - ah).abs() < 0.01, "ordered wet Height split {ahs} vs committed {ah}");
    assert!((ah_strip - expected_ord_h).abs() < 0.025, "ordered wet Height strip {ah_strip} expected {expected_ord_h}");

    let mut dry_height_style = height_style.clone();
    dry_height_style.wet_mix = Default::default();
    let doc_dh = make_doc();
    let tdh = target(&doc_dh);
    clear_doc(&mut r, &doc_dh, tdh);
    run_batch(&mut r, &doc_dh, make_batch(tdh, 513, DabBatchKind::Persistent, true, true, 0, 1, dry_height_style, extent), &[hd]);
    let adh = pixel_at(&canonical_pixels(&mut r), 128, 64, 64)[3];
    assert!((adh - expected_ord_h).abs() < 0.015, "ordered dry Height committed {adh} expected {expected_ord_h}");

    let diff_style = wet_ordered_base(GrainBlendMode::Difference, GrainPlacement::Moving, const_ff_id.clone(), full_tip_id.clone(), 1.0);
    let mut dd = make_dab([64.0, 64.0], 24.0, [0.1, 0.2, 0.8, 1.0], 1.0, 1.0);
    dd.material[0] = 1.0;
    let doc_d = make_doc();
    let td = target(&doc_d);
    clear_doc(&mut r, &doc_d, td);
    run_batch(&mut r, &doc_d, make_batch(td, 515, DabBatchKind::Persistent, true, true, 0, 1, diff_style.clone(), extent), &[dd]);
    let ad = pixel_at(&canonical_pixels(&mut r), 128, 64, 64)[3];
    let mut dry_diff_style = diff_style.clone();
    dry_diff_style.wet_mix = Default::default();
    let doc_dd = make_doc();
    let tdd = target(&doc_dd);
    clear_doc(&mut r, &doc_dd, tdd);
    run_batch(&mut r, &doc_dd, make_batch(tdd, 517, DabBatchKind::Persistent, true, true, 0, 1, dry_diff_style, extent), &[dd]);
    let add = pixel_at(&canonical_pixels(&mut r), 128, 64, 64)[3];
    let strip_d = stamp_preview_readback(&mut r, BrushStampRequest {
        style: diff_style, dabs: vec![dd],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 516);
    assert_eq!(ad, 0.0, "ordered wet extended Difference(14) at tip=1 g=1 d=1 must be 0, not native Multiply 1");
    assert_eq!(add, 0.0, "ordered dry extended Difference(14) at tip=1 g=1 d=1 must be 0");
    assert_eq!(strip_alpha(&strip_d, 64, 64), 0, "ordered wet strip Difference(14) must be 0");

    let ctrl_style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let mut ctrl_dab = make_dab([64.0, 64.0], 24.0, [0.2, 0.4, 0.7, 1.0], 0.8, 1.0);
    ctrl_dab.material[0] = 1.0;
    let doc_ctrl = make_doc();
    let tctrl = target(&doc_ctrl);
    clear_doc(&mut r, &doc_ctrl, tctrl);
    run_batch(&mut r, &doc_ctrl, make_batch(tctrl, 520, DabBatchKind::Persistent, true, true, 0, 1, ctrl_style.clone(), extent), &[ctrl_dab]);
    let ctrl_px = canonical_pixels(&mut r);
    let ctrl_sw = stamp_preview_readback(&mut r, BrushStampRequest {
        style: ctrl_style.clone(), dabs: vec![ctrl_dab],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 521);
    for (idx, (native_grain, placement, mode)) in [
        (false, GrainPlacement::CanvasFixed, GrainBlendMode::Contact),
        (false, GrainPlacement::Moving, GrainBlendMode::Contact),
        (false, GrainPlacement::PerStroke, GrainBlendMode::Contact),
        (false, GrainPlacement::FollowsStroke, GrainBlendMode::Multiply),
        (true, GrainPlacement::FollowsStroke, GrainBlendMode::Normal),
        (true, GrainPlacement::FollowsStroke, GrainBlendMode::Difference),
        (true, GrainPlacement::PerStroke, GrainBlendMode::Contact),
    ].into_iter().enumerate() {
        let mut bad = ctrl_style.clone();
        bad.native_grain = native_grain;
        bad.grain = Some(BrushGrain {
            texture: Some(half_x_id.clone()), depth: 1.0, placement, mode, ..BrushGrain::default()
        });
        let doc_b = make_doc();
        let tb = target(&doc_b);
        clear_doc(&mut r, &doc_b, tb);
        run_batch(&mut r, &doc_b, make_batch(tb, 525 + idx as u64, DabBatchKind::Persistent, true, true, 0, 1, bad.clone(), extent), &[ctrl_dab]);
        assert_eq!(canonical_pixels(&mut r), ctrl_px, "disabled combination ({native_grain},{placement:?},{mode:?}) must be inert on canvas");
        let bad_sw = stamp_preview_readback(&mut r, BrushStampRequest {
            style: bad, dabs: vec![ctrl_dab],
            bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
            shape_strength: None, size: [128, 128], colored_ground: None,
            pad: false,
        }, 535 + idx as u64);
        assert_eq!(bad_sw.bytes, ctrl_sw.bytes, "disabled combination ({native_grain},{placement:?},{mode:?}) must be inert on swatch");
    }

    let mut ord_ctrl = ordered_tip::ordered(BrushAccumulation::Flow);
    ord_ctrl.diameter = 48.0;
    ord_ctrl.tip = BrushTip::Mask(full_tip_id.clone());
    let doc_oc = make_doc();
    let toc = target(&doc_oc);
    clear_doc(&mut r, &doc_oc, toc);
    run_batch(&mut r, &doc_oc, make_batch(toc, 545, DabBatchKind::Persistent, true, true, 0, 1, ord_ctrl.clone(), extent), &[ctrl_dab]);
    let ord_ctrl_px = canonical_pixels(&mut r);
    let ord_ctrl_sw = stamp_preview_readback(&mut r, BrushStampRequest {
        style: ord_ctrl.clone(), dabs: vec![ctrl_dab],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 546);
    for (idx, (placement, mode)) in [
        (GrainPlacement::FollowsStroke, GrainBlendMode::Multiply),
        (GrainPlacement::CanvasFixed, GrainBlendMode::Contact),
        (GrainPlacement::PerStroke, GrainBlendMode::Contact),
    ].into_iter().enumerate() {
        let mut ord_bad = ord_ctrl.clone();
        ord_bad.grain = Some(BrushGrain {
            texture: Some(half_x_id.clone()), depth: 1.0, placement, mode, ..BrushGrain::default()
        });
        let doc_ob = make_doc();
        let tob = target(&doc_ob);
        clear_doc(&mut r, &doc_ob, tob);
        run_batch(&mut r, &doc_ob, make_batch(tob, 547 + idx as u64, DabBatchKind::Persistent, true, true, 0, 1, ord_bad.clone(), extent), &[ctrl_dab]);
        assert_eq!(canonical_pixels(&mut r), ord_ctrl_px, "ordered disabled ({placement:?},{mode:?}) must be inert on canvas");
        let ord_bad_sw = stamp_preview_readback(&mut r, BrushStampRequest {
            style: ord_bad, dabs: vec![ctrl_dab],
            bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
            shape_strength: None, size: [128, 128], colored_ground: None,
            pad: false,
        }, 552 + idx as u64);
        assert_eq!(ord_bad_sw.bytes, ord_ctrl_sw.bytes, "ordered disabled ({placement:?},{mode:?}) must be inert on swatch");
    }

    let stripe_hi_id = AssetId::from("test:shimmer-fine-stripes");
    let mut stripe_hi = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 0..64usize {
            let phase = ((x * 4 + y * 4) % 64) as f32 / 64.0 * std::f32::consts::TAU;
            stripe_hi[y * 64 + x] = ((phase.sin() * 0.5 + 0.5) * 255.0).round() as u8;
        }
    }
    r.prepare_asset(&stripe_hi_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &stripe_hi }).unwrap();
    for (mode, diam, max_rel_var) in [
        (GrainBlendMode::Multiply, 24.0_f32, 0.03_f32),
        (GrainBlendMode::Multiply, 12.0, 0.04),
        (GrainBlendMode::Contact, 24.0, 0.06),
        (GrainBlendMode::Contact, 12.0, 0.08),
    ] {
        let mut sh = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        sh.diameter = diam;
        sh.grain = Some(BrushGrain {
            texture: Some(stripe_hi_id.clone()),
            depth: 1.0,
            placement: GrainPlacement::FollowsStroke,
            mode,
            repeat_length: 2.0,
            texture_width: 1.0,
            start_at_stroke_start: true,
            edge_softness: 0.12,
            contact_gain: 1.0,
            contact_contrast: 1.0,
            contact_rim_relief: 0.0,
            contact_rim_fade: 0.1,
            ..BrushGrain::default()
        });
        let mut masses = Vec::new();
        for step in 0..5u32 {
            let sub = step as f32 * 0.2;
            let spacing = (diam * 0.1).max(1.0);
            let n = (80.0 / spacing).round() as usize;
            let dabs: Vec<Dab> = (0..=n).map(|i| {
                let s_px = i as f32 * spacing;
                let mut d = make_dab([24.0 + sub + s_px, 64.0 + sub], diam * 0.5, [0.1, 0.2, 0.7, 1.0], 1.0, 0.85);
                d.material[0] = if mode == GrainBlendMode::Contact { 0.4 } else { 1.0 };
                d.contact[1] = 0.12;
                d.contact[2] = s_px / diam;
                d.previous_contact = [0.0, 0.0, 0.0, diam];
                d
            }).collect();
            let doc_s = make_doc();
            let ts = target(&doc_s);
            clear_doc(&mut r, &doc_s, ts);
            run_batch(&mut r, &doc_s, make_batch(ts, 550 + step as u64, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, sh.clone(), extent), &dabs);
            let px = canonical_pixels(&mut r);
            masses.push(px.iter().map(|p| p[3]).sum::<f32>());
        }
        let min_m = masses.iter().copied().fold(f32::INFINITY, f32::min);
        let max_m = masses.iter().copied().fold(0.0_f32, f32::max);
        let mean_m = masses.iter().sum::<f32>() / masses.len() as f32;
        assert!(mean_m > 100.0 && (max_m - min_m) / mean_m < max_rel_var, "{mode:?} D={diam}: subpixel ink mass shimmer: {masses:?}");
    }
}

#[test]
fn stock_stamp_presets_unchanged_with_new_features_off() {
    let extent = [128u32, 128];
    let color_f32 = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let mut r = WgpuRasterizer::new_native_headless(color_f32).unwrap();
    let adj_id = AssetId::from("test:legacy-adjusted-grain");
    let mut adj_bytes = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 0..64usize {
            adj_bytes[y * 64 + x] = if x < 32 { 80 } else { 200 };
        }
    }
    r.prepare_asset(&adj_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &adj_bytes }).unwrap();
    let full_tip_id = AssetId::from("test:legacy-full-tip");
    r.prepare_asset(&full_tip_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![255u8; 64 * 64] }).unwrap();

    for (placement, contrast, brightness, invert, rot, sc, rt, tilt_c, exp_mass, exp_probes) in [
        (
            GrainPlacement::CanvasFixed, 0.4_f32, 0.1_f32, false, 0.3_f32, 0.0_f32, 0.0_f32, false,
            1781.423_f32, [(56u32, 64u32, 1.0000_f32), (64, 64, 1.0000), (72, 64, 1.0000)],
        ),
        (
            GrainPlacement::CanvasFixed, -0.3, -0.1, true, -0.4, 0.0, 0.0, false,
            989.188, [(56, 64, 0.5304), (64, 64, 0.5304), (72, 64, 0.5304)],
        ),
        (
            GrainPlacement::Moving, 0.4, 0.1, false, 0.2, 0.5, 0.5, true,
            1509.483, [(56, 64, 1.0000), (64, 64, 0.4066), (72, 64, 0.3089)],
        ),
    ] {
        let mut st = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        st.diameter = 48.0;
        st.tip = BrushTip::Mask(full_tip_id.clone());
        st.grain = Some(BrushGrain {
            texture: Some(adj_id.clone()), depth: 1.0, placement, mode: GrainBlendMode::Multiply,
            scale: 1.0, brightness, contrast, invert, rotation_radians: rot,
            scale_with_size: sc, rotate_with_stroke: rt, tilt_size_compression: tilt_c,
            ..BrushGrain::default()
        });
        let mut d = make_dab([64.0, 64.0], 24.0, [0.1, 0.2, 0.8, 1.0], 1.0, 1.0);
        d.material[0] = 1.0;
        d.contact[1] = 0.4;
        d.previous_contact = [0.0, 0.0, 0.35, 32.0];
        let doc = doc_with_color(extent, color_f32);
        let t = target(&doc);
        let empty = doc.target_raster(t).unwrap().clone();
        submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty)], ..packet(doc.scene(), extent) });
        submit_settled(&mut r, FramePacket {
            dabs: &[d],
            dab_batches: &[make_batch(t, 600, DabBatchKind::Persistent, true, true, 0, 1, st, extent)],
            ..packet(doc.scene(), extent)
        });
        let px = canonical_pixels(&mut r);
        let mass: f32 = px.iter().map(|p| p[3]).sum();
        assert!((mass - exp_mass).abs() < 2.0, "adjusted {placement:?} mass {mass} expected parent {exp_mass}");
        for (x, y, exp_a) in exp_probes {
            let got = pixel_at(&px, 128, x, y)[3];
            assert!((got - exp_a).abs() < 0.015, "adjusted {placement:?} ({x},{y}) got {got} expected parent {exp_a}");
        }
    }

    let ext256 = [256u32, 256];
    let color_u8 = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r2 = WgpuRasterizer::new_native_headless(color_u8).unwrap();
    let doc2 = doc_with_color(ext256, color_u8);
    let t2 = target(&doc2);
    let paper = doc2.paper_binding(t2);
    r2.prepare_paper_binding(&paper, crate::startup::BRUSH).unwrap();
    for (preset, exp_mass, exp_center, exp_north) in [
        (DefaultBrushPreset::Paintbrush, 10808.76_f32, [0.0806_f32, 0.0170, 0.0083, 0.6745], 0.706_f32),
        (DefaultBrushPreset::DryScumble, 6608.13, [0.0083, 0.0083, 0.0073, 0.4100], 0.817),
        (DefaultBrushPreset::TexturedFlat, 10568.52, [0.0131, 0.0131, 0.0131, 0.6885], 0.689),
    ] {
        let brush = default_brush(preset);
        if let Some(grain) = &brush.grain {
            assert!(!grain.follows_stroke() && !grain.is_contact(), "{preset:?} must keep stock grain mode");
        }
        let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.paper = Some(paper.clone());
        let stroke_id = StrokeId(200 + preset as u64);
        let stroke = layer_core::Stroke::new(
            stroke_id,
            t2,
            StrokeTool::Brush,
            brush,
            Arc::from([
                layer_core::StrokePoint { position: Point { x: 64.0, y: 128.0 }, pressure: 0.7, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 0 },
                layer_core::StrokePoint { position: Point { x: 192.0, y: 128.0 }, pressure: 0.7, tilt: [0.0; 2], twist: 0.0, elapsed_micros: 20_000 },
            ]),
        ).unwrap();
        let mut dabs = Vec::new();
        layer_engine::DabGenerator::generate(&stroke, RgbSpace::Srgb, &mut dabs);
        let empty = doc2.target_raster(t2).unwrap().clone();
        submit_settled(&mut r2, FramePacket { restore_rasters: &[(t2, empty.clone())], ..packet(doc2.scene(), ext256) });
        let batch = make_batch(t2, stroke_id.0, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), ext256);
        submit_settled(&mut r2, FramePacket { dabs: &dabs, dab_batches: &[batch], ..packet(doc2.scene(), ext256) });
        let px_whole = canonical_pixels(&mut r2);
        let split_at = dabs.len() / 2;
        submit_settled(&mut r2, FramePacket { restore_rasters: &[(t2, empty)], ..packet(doc2.scene(), ext256) });
        let b0 = make_batch(t2, stroke_id.0, DabBatchKind::Persistent, true, false, 0, split_at as u32, style.clone(), ext256);
        let b1 = make_batch(t2, stroke_id.0, DabBatchKind::Persistent, false, true, split_at as u32, (dabs.len() - split_at) as u32, style, ext256);
        submit_settled(&mut r2, FramePacket { dabs: &dabs, dab_batches: &[b0], ..packet(doc2.scene(), ext256) });
        submit_settled(&mut r2, FramePacket { dabs: &dabs, dab_batches: &[b1], ..packet(doc2.scene(), ext256) });
        let px_split = canonical_pixels(&mut r2);

        let mass: f32 = px_whole.iter().map(|p| p[3]).sum();
        let center = pixel_at(&px_whole, 256, 128, 128);
        let north = pixel_at(&px_whole, 256, 128, 116)[3];
        let bg_a = pixel_at(&px_whole, 256, 8, 8)[3];
        assert!((mass - exp_mass).abs() < exp_mass * 0.015, "{preset:?} mass {mass} expected parent {exp_mass}");
        for ch in 0..4 {
            assert!((center[ch] - exp_center[ch]).abs() < 0.015, "{preset:?} center ch={ch} got {center:?} expected {exp_center:?}");
        }
        assert!((north - exp_north).abs() < 0.02, "{preset:?} north (128,116) got {north} expected parent {exp_north}");
        assert_eq!(bg_a, 0.0, "{preset:?} background must stay clear");
        let max_split_diff = px_whole.iter().zip(&px_split)
            .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
            .fold(0.0_f32, f32::max);
        assert!(max_split_diff < 0.015, "{preset:?} whole vs split drifted by {max_split_diff}");
    }
}

fn strip_alpha(img: &ReadbackImage, x: u32, y: u32) -> u8 {
    if img.stride >= img.width * 4 {
        img.bytes[(y * img.stride + x * 4 + 3) as usize]
    } else {
        img.bytes[(y * img.stride + x) as usize]
    }
}

fn assert_wet_paper_strip(native: &[[f32; 4]], strip: &ReadbackImage, label: &str) {
    const PAPER_TOOTH: f32 = 0.65;
    const EDGE_SOFTNESS: f32 = 0.12;
    const FILTER_WEIGHT_STEP: f32 = 1.0 / 256.0;
    let filter_step = (255.0 * 1.5 * PAPER_TOOTH / EDGE_SOFTNESS * FILTER_WEIGHT_STEP).ceil() as i32;
    let off: Vec<_> = (28..60u32).flat_map(|y| (28..60u32).map(move |x| (x, y))).filter_map(|(x, y)| {
        let nat = (pixel_at(native, 128, x + 20, y + 20)[3] * 255.0).round() as i32;
        let stp = i32::from(strip_alpha(strip, x, y));
        ((nat - stp).abs() > 2).then_some((x, y, nat, stp))
    }).collect();
    assert!(off.len() <= 4 && off.iter().all(|(_, _, nat, stp)| (nat - stp).abs() <= 2 + filter_step),
        "{label} mismatch at (x, y, native, strip): {off:?}");
}

fn raw_paper_binding(
    r: &mut WgpuRasterizer,
    extent: [u32; 2],
    bytes: &[u8],
    mapping: layer_core::Affine64,
    target_offset: [i64; 2],
) -> layer_core::paper::PaperBinding {
    use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
    let interpretation = SourceInterpretation {
        channels: SourceChannels::Gray,
        depth: layer_core::color::SampleDepth::U8,
        profile: Default::default(),
        profile_assumed: false,
    };
    let mut builder = SourceBuilder::new(extent, interpretation, 1 << 22).unwrap();
    for row in bytes.chunks_exact(extent[0] as usize) {
        builder.push_row(row).unwrap();
    }
    let mut source = builder.finish().unwrap();
    source.resolution = Some(layer_core::ImageResolution::ppi(300));
    let texture = layer_core::TextureSource::Image(layer_core::Image::new(Arc::new(source)));
    let binding = layer_core::paper::PaperBinding {
        surface: Arc::new(layer_core::paper::PaperSurface { texture, mapping }),
        target_offset,
    };
    let id = r.papers.insert_raw_test_paper(&r.device, &r.queue, &binding, bytes).unwrap();
    let (readback, read_ext) = r.papers.read_baked_level0(&r.device, &r.queue, &id);
    assert_eq!(read_ext, extent);
    assert_eq!(readback, bytes);
    binding
}

#[test]
fn paper_tooth_math_gaps_and_zero_cost_when_off() {
    let extent = [128u32, 128];
    let color_u8 = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let color_f32 = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let mut r_off = WgpuRasterizer::new_native_headless(color_u8).unwrap();
    let full_tip_id = AssetId::from("test:pt-full-tip");
    let zero_tex_id = AssetId::from("test:pt-zero-tex");
    let qtr_tex_id = AssetId::from("test:pt-qtr-tex");
    for (id, fill) in [(&full_tip_id, 255u8), (&zero_tex_id, 0u8), (&qtr_tex_id, 64u8)] {
        r_off.prepare_asset(id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![fill; 64 * 64] }).unwrap();
    }
    let doc_off = doc_with_color(extent, color_u8);
    let toff = target(&doc_off);
    let mut dry_off = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    dry_off.diameter = 48.0;
    dry_off.tip = BrushTip::Mask(full_tip_id.clone());
    dry_off.paper = Some(doc_off.paper_binding(toff));
    dry_off.grain = Some(BrushGrain {
        texture: Some(qtr_tex_id.clone()), depth: 1.0, placement: GrainPlacement::CanvasFixed,
        mode: GrainBlendMode::Contact, contact_contrast: 1.0, edge_softness: 0.12,
        contact_rim_relief: 0.0, contact_rim_fade: 0.1, paper_tooth: 0.0, ..BrushGrain::default()
    });
    let mut dab_off = make_dab([64.0, 64.0], 24.0, [0.1, 0.3, 0.7, 1.0], 1.0, 1.0);
    dab_off.material[0] = 1.0;
    dab_off.contact[1] = 0.12;
    submit_settled(&mut r_off, FramePacket {
        dabs: &[dab_off],
        dab_batches: &[make_batch(toff, 700, DabBatchKind::Persistent, true, true, 0, 1, dry_off.clone(), extent)],
        ..packet(doc_off.scene(), extent)
    });
    let mut wet_off = dry_off.clone();
    wet_off.wet_mix = layer_core::BrushWetMix { dilution: 0.5, charge: 1.0, attack: 1.0, pull: 0.1, ..Default::default() };
    let mut dab_off_w = dab_off;
    dab_off_w.material[2] = 1.0;
    dab_off_w.dilution = wet_off.wet_mix.dilution;
    submit_settled(&mut r_off, FramePacket {
        dabs: &[dab_off_w],
        dab_batches: &[make_batch(toff, 701, DabBatchKind::Persistent, true, true, 0, 1, wet_off.clone(), extent)],
        ..packet(doc_off.scene(), extent)
    });
    let _ = stamp_preview_readback(&mut r_off, BrushStampRequest {
        style: dry_off.clone(), dabs: vec![dab_off],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 702);
    let _ = stamp_preview_readback(&mut r_off, BrushStampRequest {
        style: wet_off.clone(), dabs: vec![dab_off_w],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 703);
    assert!(r_off.pipelines.stamp.accum_paper.iter().flatten().all(|p| !p.ready()));
    assert!(r_off.pipelines.stamp.wet_deposit_paper.iter().all(|p| !p.ready()));
    assert!(!r_off.pipelines.stamp.preview_paper.ready());
    assert!(!r_off.pipelines.stamp.preview_second_paper.ready());

    let k = 300.0 / 25.4;
    let id_map = layer_core::Affine64([k, 0.0, 0.0, k, 0.0, 0.0]);
    for &doc_color in &[color_u8, color_f32] {
        let mut r = WgpuRasterizer::new_native_headless(doc_color).unwrap();
        for (id, fill) in [(&full_tip_id, 255u8), (&zero_tex_id, 0u8), (&qtr_tex_id, 64u8)] {
            r.prepare_asset(id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![fill; 64 * 64] }).unwrap();
        }
        let p0 = raw_paper_binding(&mut r, [64, 64], &vec![0u8; 64 * 64], id_map, [0; 2]);
        let p_mid = raw_paper_binding(&mut r, [64, 64], &vec![128u8; 64 * 64], id_map, [0; 2]);
        let p1 = raw_paper_binding(&mut r, [64, 64], &vec![255u8; 64 * 64], id_map, [0; 2]);
        let doc = doc_with_color(extent, doc_color);
        let t = target(&doc);
        let empty = doc.target_raster(t).unwrap().clone();

        let eval_center = |r: &mut WgpuRasterizer, style: DabStyle, dabs: &[Dab], id: u64, split: bool| -> f32 {
            submit_settled(r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
            if split && dabs.len() > 1 {
                let mid = dabs.len() / 2;
                let b0 = make_batch(t, id, DabBatchKind::Persistent, true, false, 0, mid as u32, style.clone(), extent);
                let b1 = make_batch(t, id, DabBatchKind::Persistent, false, true, mid as u32, (dabs.len() - mid) as u32, style, extent);
                submit_settled(r, FramePacket { dabs, dab_batches: &[b0], ..packet(doc.scene(), extent) });
                submit_settled(r, FramePacket { dabs, dab_batches: &[b1], ..packet(doc.scene(), extent) });
            } else {
                let b = make_batch(t, id, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent);
                submit_settled(r, FramePacket { dabs, dab_batches: &[b], ..packet(doc.scene(), extent) });
            }
            pixel_at(&canonical_pixels(r), 128, 64, 64)[3]
        };

        let make_pt_style = |tex: &AssetId, paper: &layer_core::paper::PaperBinding, c: f32, p: f32, streaks: f32, gaps: bool, wet: bool| {
            let mut st = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
            st.diameter = 48.0;
            st.tip = BrushTip::Mask(full_tip_id.clone());
            st.paper = Some(paper.clone());
            st.grain = Some(BrushGrain {
                texture: Some(tex.clone()), depth: 1.0, placement: GrainPlacement::CanvasFixed,
                mode: GrainBlendMode::Contact, contact_contrast: c, paper_tooth: p,
                interior_streaks: streaks, edge_softness: 0.12, contact_rim_relief: 0.0,
                contact_rim_fade: 0.1, gaps_stay_empty: gaps, ..BrushGrain::default()
            });
            if wet {
                st.wet_mix = layer_core::BrushWetMix { pull: 0.15, charge_depletion: 0.002, ..Default::default() };
            }
            st
        };
        let make_pt_dab = |load: f32, streaks: f32, rgb: [f32; 3]| {
            let mut d = make_dab([64.0, 64.0], 24.0, [rgb[0], rgb[1], rgb[2], 1.0], 1.0, 1.0);
            d.material = [load, 0.1, 1.0, streaks];
            d.contact[1] = 0.12;
            d
        };

        for (case_idx, (wet, two_color)) in [(false, false), (false, true), (true, false)].into_iter().enumerate() {
            let dabs = if two_color {
                vec![make_pt_dab(0.972, 0.0, [0.1, 0.2, 0.8]), make_pt_dab(0.972, 0.0, [0.8, 0.2, 0.1])]
            } else {
                vec![make_pt_dab(0.972, 0.0, [0.1, 0.2, 0.8])]
            };
            let st0 = make_pt_style(&zero_tex_id, &p0, 0.65, 0.65, 0.0, false, wet);
            let st_mid = make_pt_style(&zero_tex_id, &p_mid, 0.65, 0.65, 0.0, false, wet);
            let a0 = eval_center(&mut r, st0.clone(), &dabs, 710 + case_idx as u64 * 10, false);
            let a_mid = eval_center(&mut r, st_mid.clone(), &dabs, 711 + case_idx as u64 * 10, false);
            assert_eq!(a0, 0.0, "{doc_color:?} wet={wet} color={two_color}: H=0 must give 0");
            assert!(a_mid > 0.99, "{doc_color:?} wet={wet} color={two_color}: H=0.5 must give full mask, got {a_mid}");
            if !two_color && doc_color == color_u8 {
                let sw0 = stamp_preview_readback(&mut r, BrushStampRequest {
                    style: st0, dabs: dabs.clone(),
                    bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
                    shape_strength: None, size: [128, 128], colored_ground: None,
                    pad: false,
                }, 712 + case_idx as u64 * 10);
                let sw_mid = stamp_preview_readback(&mut r, BrushStampRequest {
                    style: st_mid, dabs: dabs.clone(),
                    bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
                    shape_strength: None, size: [128, 128], colored_ground: None,
                    pad: false,
                }, 713 + case_idx as u64 * 10);
                assert_eq!(strip_alpha(&sw0, 64, 64), 0, "wet={wet} strip H=0");
                assert_eq!(strip_alpha(&sw_mid, 64, 64), 255, "wet={wet} strip H=0.5");
            }

            let top_dabs: Vec<Dab> = (0..6).map(|i| {
                let rgb = if two_color && i % 2 == 1 { [0.8, 0.2, 0.1] } else { [0.1, 0.2, 0.8] };
                make_pt_dab(2.0, 0.06, rgb)
            }).collect();
            for (h_idx, paper) in [&p0, &p1].into_iter().enumerate() {
                let st_top = make_pt_style(&qtr_tex_id, paper, 0.65, 0.65, 0.06, false, wet);
                let a_top = eval_center(&mut r, st_top.clone(), &top_dabs, 740 + case_idx as u64 * 10 + h_idx as u64, false);
                assert!((a_top - 0.955).abs() < 0.015, "{doc_color:?} wet={wet} color={two_color} h={h_idx}: got {a_top} want ~0.955");
                if !two_color && doc_color == color_u8 {
                    let sw_top = stamp_preview_readback(&mut r, BrushStampRequest {
                        style: st_top, dabs: top_dabs.clone(),
                        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
                        shape_strength: None, size: [128, 128], colored_ground: None,
                        pad: false,
                    }, 745 + case_idx as u64 * 10 + h_idx as u64);
                    let got = f32::from(strip_alpha(&sw_top, 64, 64)) / 255.0;
                    assert!((got - 0.955).abs() < 0.02, "wet={wet} h={h_idx} strip top got {got}");
                }
            }

            for (g_idx, (c, p)) in [(0.8_f32, 0.2_f32), (0.65, 0.65), (0.4, 0.8), (2.0, 0.25)].into_iter().enumerate() {
                let cap_load = (c - p.min(c)).clamp(0.0, 1.0);
                let gap_dabs: Vec<Dab> = (0..6).map(|i| {
                    let rgb = if two_color && i % 2 == 1 { [0.8, 0.2, 0.1] } else { [0.1, 0.2, 0.8] };
                    make_pt_dab(cap_load, 0.0, rgb)
                }).collect();
                let st_gap = make_pt_style(&zero_tex_id, &p1, c, p, 0.0, true, wet);
                let a_gap = eval_center(&mut r, st_gap.clone(), &gap_dabs, 780 + (case_idx * 10 + g_idx) as u64, true);
                assert_eq!(a_gap, 0.0, "{doc_color:?} wet={wet} color={two_color} gaps C={c} P={p} H=1 must be exact 0");
                if !two_color && doc_color == color_u8 {
                    let sw_gap = stamp_preview_readback(&mut r, BrushStampRequest {
                        style: st_gap, dabs: gap_dabs,
                        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
                        shape_strength: None, size: [128, 128], colored_ground: None,
                        pad: false,
                    }, 790 + (case_idx * 10 + g_idx) as u64);
                    assert_eq!(strip_alpha(&sw_gap, 64, 64), 0, "wet={wet} strip gaps C={c} P={p}");
                }
            }

            let st_unclamped = make_pt_style(&zero_tex_id, &p1, 1.3, 0.0, 0.0, false, wet);
            let miss_dabs = if two_color {
                vec![make_pt_dab(1.2, 0.0, [0.1, 0.2, 0.8]), make_pt_dab(1.2, 0.0, [0.8, 0.2, 0.1])]
            } else {
                vec![make_pt_dab(1.2, 0.0, [0.1, 0.2, 0.8])]
            };
            let a_miss = eval_center(&mut r, st_unclamped.clone(), &miss_dabs, 820 + case_idx as u64, false);
            assert_eq!(a_miss, 0.0, "{doc_color:?} wet={wet} color={two_color} P=0 C=1.3 L=1.2 B=0 must miss");
            if !two_color && doc_color == color_u8 {
                let sw_miss = stamp_preview_readback(&mut r, BrushStampRequest {
                    style: st_unclamped, dabs: miss_dabs,
                    bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
                    shape_strength: None, size: [128, 128], colored_ground: None,
                    pad: false,
                }, 825 + case_idx as u64);
                assert_eq!(strip_alpha(&sw_miss, 64, 64), 0, "wet={wet} strip P=0 unclamped miss");
            }
        }

        if doc_color == color_u8 {
            let dormant_modes = [
                (GrainPlacement::CanvasFixed, GrainBlendMode::Multiply, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Subtract, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Height, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::LinearHeight, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Outline, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Burn, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Dodge, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Overlay, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Darken, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::HardMix, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Compare, true, false),
                (GrainPlacement::PerStroke, GrainBlendMode::Contact, true, false),
                (GrainPlacement::PerStroke, GrainBlendMode::Multiply, true, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Contact, false, false),
                (GrainPlacement::CanvasFixed, GrainBlendMode::Contact, true, true),
            ];
            let d0 = make_pt_dab(0.9, 0.0, [0.1, 0.4, 0.7]);
            for (idx, (placement, mode, native, ordered)) in dormant_modes.into_iter().enumerate() {
                let mut base = if ordered {
                    ordered_tip::ordered(BrushAccumulation::Flow)
                } else {
                    stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal)
                };
                base.diameter = 48.0;
                base.tip = BrushTip::Mask(full_tip_id.clone());
                base.native_grain = native;
                base.paper = Some(p0.clone());
                base.grain = Some(BrushGrain {
                    texture: Some(qtr_tex_id.clone()), depth: 0.7, placement, mode,
                    paper_tooth: 0.0, ..BrushGrain::default()
                });
                let mut dormant = base.clone();
                dormant.grain.as_mut().unwrap().paper_tooth = 0.65;
                assert!(!dormant.grain_eligibility().paper_tooth, "case {idx} must keep paper_tooth dormant");
                submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
                submit_settled(&mut r, FramePacket {
                    dabs: &[d0], dab_batches: &[make_batch(t, 850 + idx as u64 * 2, DabBatchKind::Persistent, true, true, 0, 1, base.clone(), extent)],
                    ..packet(doc.scene(), extent)
                });
                let px_base = canonical_pixels(&mut r);
                submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
                submit_settled(&mut r, FramePacket {
                    dabs: &[d0], dab_batches: &[make_batch(t, 851 + idx as u64 * 2, DabBatchKind::Persistent, true, true, 0, 1, dormant.clone(), extent)],
                    ..packet(doc.scene(), extent)
                });
                assert_eq!(canonical_pixels(&mut r), px_base, "dormant paper_tooth case {idx} drifted on canvas");
                let sw_base = stamp_preview_readback(&mut r, BrushStampRequest {
                    style: base, dabs: vec![d0],
                    bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
                    shape_strength: None, size: [128, 128], colored_ground: None,
                    pad: false,
                }, 900 + idx as u64 * 2);
                let sw_dormant = stamp_preview_readback(&mut r, BrushStampRequest {
                    style: dormant, dabs: vec![d0],
                    bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
                    shape_strength: None, size: [128, 128], colored_ground: None,
                    pad: false,
                }, 901 + idx as u64 * 2);
                assert_eq!(sw_base.bytes, sw_dormant.bytes, "dormant paper_tooth case {idx} drifted on strip");
            }
        }
    }
}

#[test]
fn paper_tooth_mapping_transforms_fallbacks_and_journeys() {
    let angle = std::f64::consts::FRAC_PI_4;
    let (s, c) = angle.sin_cos();
    let aniso_grain = crate::paper::Grain {
        tile: [1024.0, 1024.0, -37.25, -51.75],
        axes: [c as f32, (-s) as f32, s as f32, c as f32],
    };
    let u = super::binning::paper_tooth_uniform(aniso_grain, [1024, 1024], [2.0, 1.0, 0.0, 0.0], false);
    assert!((u.u_row[3] - 1.0).abs() < 1e-4, "rotated anisotropic Jacobian column LOD got {} want 1.0", u.u_row[3]);

    let extent = [128u32, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let full_tip_id = AssetId::from("test:ptm-full-tip");
    let mid_tex_id = AssetId::from("test:ptm-mid-tex");
    r.prepare_asset(&full_tip_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![255u8; 64 * 64] }).unwrap();
    r.prepare_asset(&mid_tex_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![128u8; 64 * 64] }).unwrap();

    let mut diag_bytes = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 0..64usize {
            diag_bytes[y * 64 + x] = (96 + ((x * 7 + y * 19 + (x * y) / 3) % 128)) as u8;
        }
    }
    let k = 300.0 / 25.4;
    let diag_0 = raw_paper_binding(&mut r, [64, 64], &diag_bytes, layer_core::Affine64([k, 0.0, 0.0, k, 0.0, 0.0]), [0, 0]);
    let diag_shift = layer_core::paper::PaperBinding { surface: diag_0.surface.clone(), target_offset: [-1, 0] };

    let doc = doc_with_color(extent, color);
    let t = target(&doc);
    let empty = doc.target_raster(t).unwrap().clone();
    let pt_style = |paper: layer_core::paper::PaperBinding, tex: Option<AssetId>, wet: bool| {
        let mut st = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        st.diameter = 48.0;
        st.tip = BrushTip::Mask(full_tip_id.clone());
        st.paper = Some(paper);
        st.grain = Some(BrushGrain {
            texture: tex, depth: 1.0, placement: GrainPlacement::CanvasFixed,
            mode: GrainBlendMode::Contact, contact_contrast: 0.65, paper_tooth: 0.65,
            edge_softness: 0.12, contact_rim_relief: 0.0, contact_rim_fade: 0.1, ..BrushGrain::default()
        });
        if wet {
            st.wet_mix = layer_core::BrushWetMix { pull: 0.15, charge_depletion: 0.002, ..Default::default() };
        }
        st
    };
    let dab_at = |x: f32, y: f32| {
        let mut d = make_dab([x, y], 24.0, [0.1, 0.3, 0.7, 1.0], 1.0, 0.9);
        d.material = [0.25, 0.1, 1.0, 0.0];
        d.contact[1] = 0.12;
        d
    };

    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1000, DabBatchKind::Persistent, true, true, 0, 1, pt_style(diag_0.clone(), Some(mid_tex_id.clone()), false), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_a = canonical_pixels(&mut r);
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(65.0, 64.0)],
        dab_batches: &[make_batch(t, 1001, DabBatchKind::Persistent, true, true, 0, 1, pt_style(diag_shift, Some(mid_tex_id.clone()), false), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_b = canonical_pixels(&mut r);
    for dy in 44..84u32 {
        for dx in 44..83u32 {
            assert_eq!(pixel_at(&px_a, 128, dx, dy), pixel_at(&px_b, 128, dx + 1, dy), "layer offset vs brush shift at ({dx},{dy})");
        }
    }
    assert_ne!(pixel_at(&px_a, 128, 64, 64), pixel_at(&px_a, 128, 65, 64), "asymmetric paper must vary pixel-to-pixel");

    let rot = 0.58_f64;
    let (rs, rc) = rot.sin_cos();
    let aniso_rot = layer_core::paper::PaperBinding {
        surface: Arc::new(layer_core::paper::PaperSurface {
            texture: layer_core::paper::built_in_paper("rough").unwrap().texture.clone().unwrap(),
            mapping: layer_core::Affine64([k * 1.8 * rc, k * 1.8 * rs, -k * 0.7 * rs, k * 0.7 * rc, -37.25, -51.75]),
        }),
        target_offset: [-7, 13],
    };
    let st_aniso = pt_style(aniso_rot.clone(), Some(mid_tex_id.clone()), false);
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1002, DabBatchKind::Persistent, true, true, 0, 1, st_aniso.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_aniso = canonical_pixels(&mut r);
    let sw_aniso = stamp_preview_readback(&mut r, BrushStampRequest {
        style: st_aniso.clone(), dabs: vec![dab_at(64.0, 64.0)],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [128, 128], colored_ground: None,
        pad: false,
    }, 1003);
    for y in 48..80u32 {
        for x in 48..80u32 {
            let nat = (pixel_at(&px_aniso, 128, x, y)[3] * 255.0).round() as i32;
            let stp = i32::from(strip_alpha(&sw_aniso, x, y));
            assert!((nat - stp).abs() <= 1, "rotated/negative-origin/aniso dry strip mismatch at ({x},{y}): nat={nat} strip={stp}");
        }
    }

    let st_aniso_wet = pt_style(aniso_rot, Some(mid_tex_id.clone()), true);
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1004, DabBatchKind::Persistent, true, true, 0, 1, st_aniso_wet.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_aniso_wet = canonical_pixels(&mut r);
    let sw_aniso_wet = stamp_preview_readback(&mut r, BrushStampRequest {
        style: st_aniso_wet, dabs: vec![dab_at(64.0, 64.0)],
        bounds: Rect { min: Point { x: 20.0, y: 20.0 }, max: Point { x: 108.0, y: 108.0 } },
        shape_strength: None, size: [88, 88], colored_ground: None,
        pad: false,
    }, 1005);
    assert_wet_paper_strip(&px_aniso_wet, &sw_aniso_wet, "wet strip offset invert");

    let mut checker = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 0..64usize {
            checker[y * 64 + x] = if (x + y) % 2 == 0 { 0 } else { 255 };
        }
    }
    let mini = raw_paper_binding(&mut r, [64, 64], &checker, layer_core::Affine64([k, 0.0, 0.0, k, 0.0, 0.0]), [0, 0]);
    let st_mini = pt_style(mini, Some(mid_tex_id.clone()), false);
    let sw_mini = stamp_preview_readback(&mut r, BrushStampRequest {
        style: st_mini, dabs: vec![dab_at(64.0, 64.0)],
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 128.0 } },
        shape_strength: None, size: [32, 32], colored_ground: None,
        pad: false,
    }, 1006);
    let mini_vals: Vec<f32> = (13..19u32).map(|x| f32::from(strip_alpha(&sw_mini, x, 16)) / 255.0).collect();
    let spread = mini_vals.iter().copied().fold(0.0_f32, f32::max) - mini_vals.iter().copied().fold(1.0_f32, f32::min);
    assert!(spread < 0.05 && mini_vals[0] > 0.3, "minified checkerboard paper must sample mip average: {mini_vals:?}");

    let mut doc_vis = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    doc_vis.set_paper_texture(layer_core::paper::built_in_paper("rough").unwrap().texture.clone());
    let t_vis = target(&doc_vis);
    let b_vis = doc_vis.paper_binding(t_vis);
    let mut doc_hid = doc_vis.clone();
    let paper_occ = doc_hid.bottom_paper().unwrap();
    doc_hid.artwork.occurrences.get_mut(paper_occ).unwrap().visible = false;
    assert_eq!(doc_hid.paper_binding(t_vis), b_vis, "hidden paper must keep its tooth");

    let doc_none = doc_vis.clone().without_paper().unwrap();
    let mut doc_no_tex = doc_vis.clone();
    doc_no_tex.set_paper_texture(None);
    assert_eq!(doc_none.paper_binding(t_vis), doc_no_tex.paper_binding(t_vis), "missing paper and Texture None must both use Fine tooth");

    let hot_paper = {
        let mut d = doc_vis.clone();
        d.set_paper_texture(layer_core::paper::built_in_paper("hot_press").unwrap().texture.clone());
        d.paper_binding(t_vis)
    };
    let rough_asset = AssetId::from(layer_core::paper::paper_asset_id("rough").as_str());
    let st_diff_prog = pt_style(hot_paper.clone(), Some(rough_asset.clone()), false);
    let mut st_diff_off = st_diff_prog.clone();
    st_diff_off.grain.as_mut().unwrap().paper_tooth = 0.0;
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1007, DabBatchKind::Persistent, true, true, 0, 1, st_diff_prog, extent)],
        ..packet(doc.scene(), extent)
    });
    let px_diff_prog = canonical_pixels(&mut r);
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1008, DabBatchKind::Persistent, true, true, 0, 1, st_diff_off, extent)],
        ..packet(doc.scene(), extent)
    });
    assert_ne!(px_diff_prog, canonical_pixels(&mut r), "different B and H paper programs must compose independently");

    let st_queued = pt_style(diag_0.clone(), Some(mid_tex_id.clone()), false);
    let mut doc_edit = doc.clone();
    doc_edit.set_paper_texture(layer_core::paper::built_in_paper("hot_press").unwrap().texture.clone());
    r.prepare_paper_binding(&doc_edit.paper_binding(t), crate::startup::BRUSH).unwrap();
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc_edit.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1009, DabBatchKind::Persistent, true, true, 0, 1, st_queued.clone(), extent)],
        ..packet(doc_edit.scene(), extent)
    });
    assert_eq!(canonical_pixels(&mut r), px_a, "paper edit during queued stroke must keep stroke's captured paper");

    let trace = [dab_at(44.0, 64.0), dab_at(64.0, 64.0), dab_at(84.0, 64.0)];
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &trace,
        dab_batches: &[make_batch(t, 1010, DabBatchKind::Persistent, true, true, 0, 3, st_queued.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_whole = canonical_pixels(&mut r);

    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &trace,
        dab_batches: &[
            make_batch(t, 1011, DabBatchKind::Persistent, true, false, 0, 1, st_queued.clone(), extent),
            make_batch(t, 1011, DabBatchKind::Preview, false, false, 1, 2, st_queued.clone(), extent),
        ],
        ..packet(doc.scene(), extent)
    });
    submit_settled(&mut r, FramePacket {
        dabs: &trace,
        dab_batches: &[make_batch(t, 1011, DabBatchKind::Persistent, false, true, 1, 2, st_queued.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    assert_eq!(canonical_pixels(&mut r), px_whole, "split + prediction withdrawal + commit must match whole replay");

    let fit_ext = [512u32, 512];
    let doc_fit = doc_with_color(fit_ext, color);
    let t_fit = target(&doc_fit);
    let mut r_fit = WgpuRasterizer::new_native_headless(color).unwrap();
    r_fit.prepare_asset(&full_tip_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![255u8; 64 * 64] }).unwrap();
    r_fit.prepare_asset(&mid_tex_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![128u8; 64 * 64] }).unwrap();
    let diag_fit = raw_paper_binding(&mut r_fit, [64, 64], &diag_bytes, layer_core::Affine64([k, 0.0, 0.0, k, 0.0, 0.0]), [0, 0]);
    let mut st_fit = pt_style(diag_fit, Some(mid_tex_id.clone()), false);
    st_fit.diameter = 280.0;
    st_fit.rendering.accumulation = BrushAccumulation::Max;
    let fit_dab = |x: f32, y: f32| {
        let mut d = make_dab([x, y], 140.0, [0.1, 0.3, 0.7, 1.0], 1.0, 0.9);
        d.material = [0.25, 0.1, 1.0, 0.0];
        d.contact[1] = 0.12;
        d
    };
    let fit_trace = [fit_dab(190.0, 256.0), fit_dab(256.0, 256.0), fit_dab(322.0, 256.0)];
    let fit_view = layer_render::ViewState { width_px: 256, height_px: 256, document_to_surface: [0.5, 0.0, 0.0, 0.5, 0.0, 0.0] };
    submit_ready(&mut r_fit, FramePacket {
        dabs: &fit_trace,
        dab_batches: &[make_batch(t_fit, 1012, DabBatchKind::Persistent, true, false, 0, 1, st_fit.clone(), fit_ext)],
        view: fit_view,
        ..packet(doc_fit.scene(), fit_ext)
    }).unwrap();
    let fit_before = r_fit.readback_srgb_rgba8().unwrap();
    submit_ready(&mut r_fit, FramePacket {
        dabs: &fit_trace,
        dab_batches: &[make_batch(t_fit, 1012, DabBatchKind::Preview, false, false, 1, 2, st_fit.clone(), fit_ext)],
        view: fit_view,
        ..packet(doc_fit.scene(), fit_ext)
    }).unwrap();
    assert_eq!(r_fit.stamp.active_display_preview_shift(), 1, "Fit preview must use shifted display preview");
    let fit_during = r_fit.readback_srgb_rgba8().unwrap();
    submit_ready(&mut r_fit, FramePacket { dabs: &[], dab_batches: &[], view: fit_view, ..packet(doc_fit.scene(), fit_ext) }).unwrap();
    assert_eq!(r_fit.readback_srgb_rgba8().unwrap(), fit_before, "Fit lift must restore committed pixels");
    submit_settled(&mut r_fit, FramePacket {
        dabs: &fit_trace,
        dab_batches: &[make_batch(t_fit, 1012, DabBatchKind::Persistent, false, true, 1, 2, st_fit.clone(), fit_ext)],
        ..packet(doc_fit.scene(), fit_ext)
    });
    let fit_native = r_fit.readback_srgb_rgba8().unwrap();
    let fit_mass: u64 = fit_during.as_chunks::<4>().0.iter().map(|p| u64::from(p[3])).sum();
    let native_mass: u64 = fit_native.as_chunks::<4>().0.iter().map(|p| u64::from(p[3])).sum();
    assert!((fit_mass as f64 - native_mass as f64).abs() / (native_mass.max(1) as f64) < 0.08, "Fit shifted display preview mass {fit_mass} vs native {native_mass}");
}

#[test]
fn paper_tooth_baked_h_matches_analytic_reference() {
    let extent = [128u32, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut paper_doc = Document::new(
        layer_core::authored::PortableId::random(),
        extent[0],
        extent[1],
        layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    paper_doc.set_paper_texture(layer_core::paper::built_in_paper("cold_press").unwrap().texture.clone());
    paper_doc.set_paper_relief(0.0);
    let binding = paper_doc.paper_binding(target(&paper_doc));
    let doc = doc_with_color(extent, color);
    let t = target(&doc);
    let empty = doc.target_raster(t).unwrap().clone();
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let full_tip_id = AssetId::from("test:baked-h-tip");
    let b_tex_id = AssetId::from("test:baked-h-b");
    r.prepare_asset(&full_tip_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![255u8; 64 * 64] }).unwrap();
    let mut b_bytes = vec![0u8; 64 * 64];
    for y in 0..64usize {
        for x in 0..64usize {
            b_bytes[y * 64 + x] = ((x * 5 + y * 13) % 256) as u8;
        }
    }
    r.prepare_asset(&b_tex_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &b_bytes }).unwrap();

    for wet in [false, true] {
        let mut st = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        st.diameter = 64.0;
        st.tip = BrushTip::Mask(full_tip_id.clone());
        st.paper = Some(binding.clone());
        st.grain = Some(BrushGrain {
            texture: Some(b_tex_id.clone()),
            depth: 1.0,
            placement: GrainPlacement::CanvasFixed,
            mode: GrainBlendMode::Contact,
            contact_contrast: 0.65,
            paper_tooth: 0.65,
            edge_softness: 0.12,
            contact_rim_relief: 0.0,
            contact_rim_fade: 0.1,
            scale: 1.0,
            ..BrushGrain::default()
        });
        if wet {
            st.wet_mix = layer_core::BrushWetMix { pull: 0.0, charge_depletion: 0.0, ..Default::default() };
        }
        let mut d = make_dab([64.0, 64.0], 32.0, [0.05, 0.2, 0.4, 1.0], 1.0, 1.0);
        d.material = [0.45, 0.1, 1.0, 0.0];
        d.contact[1] = 0.12;
        submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
        submit_settled(&mut r, FramePacket {
            dabs: &[d],
            dab_batches: &[make_batch(t, 1100 + u64::from(wet), DabBatchKind::Persistent, true, true, 0, 1, st, extent)],
            ..packet(doc.scene(), extent)
        });
        let px = canonical_pixels(&mut r);
        let tile = crate::paper::PaperTile::new(&binding.surface).unwrap();
        let id = tile.id(&binding.surface);
        let (h_bytes, [hw, hh]) = r.papers.read_baked_level0(&r.device, &r.queue, &id);
        let gr = tile.grain(&binding);
        let mut agree = 0usize;
        let mut total = 0usize;
        let mut mae = 0.0_f64;
        for y in 40..88u32 {
            for x in 40..88u32 {
                let u = ((x as f64 + 0.5 + f64::from(gr.tile[2])) / f64::from(gr.tile[0])).rem_euclid(1.0);
                let v = ((y as f64 + 0.5 + f64::from(gr.tile[3])) / f64::from(gr.tile[1])).rem_euclid(1.0);
                let hx = ((u * f64::from(hw) - 0.5).round().rem_euclid(f64::from(hw))) as usize;
                let hy = ((v * f64::from(hh) - 0.5).round().rem_euclid(f64::from(hh))) as usize;
                let h = f32::from(h_bytes[hy * hw as usize + hx]) / 255.0;
                let b = f32::from(b_bytes[(y as usize % 64) * 64 + (x as usize % 64)]) / 255.0;
                let off = (0.65 * (b - 0.5) + 0.65 * (h - 0.5)).clamp(-0.5, 0.5);
                let z = 0.5 * 0.45 + off;
                let t_edge = (z / 0.12).clamp(0.0, 1.0);
                let expect = if z > 0.0 { t_edge * t_edge * (3.0 - 2.0 * t_edge) } else { 0.0 };
                let got = pixel_at(&px, extent[0], x, y)[3];
                if (expect > 0.5) == (got > 0.5) { agree += 1; }
                mae += f64::from((expect - got).abs());
                total += 1;
            }
        }
        let pct = agree as f64 * 100.0 / total as f64;
        let mean_err = mae / total as f64;
        assert!(pct >= 99.0 && mean_err < 0.02, "wet={wet} baked cold_press H vs analytic: agree={pct:.2}% mae={mean_err:.4}");
    }
}

#[test]
fn paper_tooth_wet_strip_registers_fixed_b_and_h() {
    let extent = [128u32, 128];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let full_tip_id = AssetId::from("test:ptws-full-tip");
    r.prepare_asset(&full_tip_id, HostImage { width: 64, height: 64, stride: 64, format: PixelFormat::R8Unorm, bytes: &vec![255u8; 64 * 64] }).unwrap();

    let doc = doc_with_color(extent, color);
    let t = target(&doc);
    let empty = doc.target_raster(t).unwrap().clone();
    let k = 300.0 / 25.4;
    let wet_pt_style = |paper: layer_core::paper::PaperBinding| {
        let mut st = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        st.diameter = 48.0;
        st.tip = BrushTip::Mask(full_tip_id.clone());
        st.paper = Some(paper);
        st.grain = Some(BrushGrain {
            texture: None, depth: 1.0, placement: GrainPlacement::CanvasFixed,
            mode: GrainBlendMode::Contact, contact_contrast: 0.65, paper_tooth: 0.65,
            edge_softness: 0.12, contact_rim_relief: 0.0, contact_rim_fade: 0.1, ..BrushGrain::default()
        });
        st.wet_mix = layer_core::BrushWetMix { pull: 0.15, charge_depletion: 0.002, ..Default::default() };
        st
    };
    let dab_at = |x: f32, y: f32| {
        let mut d = make_dab([x, y], 24.0, [0.1, 0.3, 0.7, 1.0], 1.0, 0.9);
        d.material = [0.25, 0.1, 1.0, 0.0];
        d.contact[1] = 0.12;
        d
    };

    let mut half_bytes = vec![255u8; 64 * 64];
    for y in 0..64usize {
        for x in 48..64usize {
            half_bytes[y * 64 + x] = 0;
        }
    }
    let half_paper = raw_paper_binding(&mut r, [64, 64], &half_bytes, layer_core::Affine64([k, 0.0, 0.0, k, 0.0, 0.0]), [0, 0]);
    let st_half = wet_pt_style(half_paper);
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1200, DabBatchKind::Persistent, true, true, 0, 1, st_half.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_half = canonical_pixels(&mut r);
    let sw_half = stamp_preview_readback(&mut r, BrushStampRequest {
        style: st_half, dabs: vec![dab_at(64.0, 64.0)],
        bounds: Rect { min: Point { x: 20.0, y: 20.0 }, max: Point { x: 108.0, y: 108.0 } },
        shape_strength: None, size: [88, 88], colored_ground: None,
        pad: false,
    }, 1201);
    assert_eq!((pixel_at(&px_half, 128, 60, 64)[3] * 255.0).round() as i32, 0);
    assert_eq!(strip_alpha(&sw_half, 40, 44), 0);
    assert!((pixel_at(&px_half, 128, 68, 64)[3] * 255.0).round() as i32 > 200);
    assert_wet_paper_strip(&px_half, &sw_half, "shared 64x64 wet strip B/H");

    let (rs, rc) = 0.58_f64.sin_cos();
    let aniso_rot = layer_core::paper::PaperBinding {
        surface: Arc::new(layer_core::paper::PaperSurface {
            texture: layer_core::paper::built_in_paper("rough").unwrap().texture.clone().unwrap(),
            mapping: layer_core::Affine64([k * 1.8 * rc, k * 1.8 * rs, -k * 0.7 * rs, k * 0.7 * rc, -37.25, -51.75]),
        }),
        target_offset: [-7, 13],
    };
    let st_aniso = wet_pt_style(aniso_rot);
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1202, DabBatchKind::Persistent, true, true, 0, 1, st_aniso.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_aniso = canonical_pixels(&mut r);
    let sw_aniso = stamp_preview_readback(&mut r, BrushStampRequest {
        style: st_aniso, dabs: vec![dab_at(64.0, 64.0)],
        bounds: Rect { min: Point { x: 20.0, y: 20.0 }, max: Point { x: 108.0, y: 108.0 } },
        shape_strength: None, size: [88, 88], colored_ground: None,
        pad: false,
    }, 1203);
    assert_wet_paper_strip(&px_aniso, &sw_aniso, "rotated anisotropic shared wet strip");

    let rot_half = raw_paper_binding(
        &mut r,
        [64, 64],
        &half_bytes,
        layer_core::Affine64([k * rc, k * rs, -k * rs, k * rc, -13.5, 9.25]),
        [-5, 7],
    );
    let st_unequal = wet_pt_style(rot_half);
    submit_settled(&mut r, FramePacket { restore_rasters: &[(t, empty.clone())], ..packet(doc.scene(), extent) });
    submit_settled(&mut r, FramePacket {
        dabs: &[dab_at(64.0, 64.0)],
        dab_batches: &[make_batch(t, 1204, DabBatchKind::Persistent, true, true, 0, 1, st_unequal.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let px_unequal = canonical_pixels(&mut r);
    let sw_unequal = stamp_preview_readback(&mut r, BrushStampRequest {
        style: st_unequal, dabs: vec![dab_at(64.0, 64.0)],
        bounds: Rect { min: Point { x: 41.75, y: 20.0 }, max: Point { x: 85.75, y: 108.0 } },
        shape_strength: None, size: [88, 88], colored_ground: None,
        pad: false,
    }, 1205);
    let (mut saw_empty, mut saw_filled) = (false, false);
    for y in 28..60u32 {
        for i in 6..38u32 {
            let nat = (pixel_at(&px_unequal, 128, i + 42, y + 20)[3] * 255.0).round() as i32;
            let stp = i32::from(strip_alpha(&sw_unequal, 2 * i + 1, y));
            saw_empty |= nat == 0 && stp == 0;
            saw_filled |= nat > 200 && stp > 200;
            assert!((nat - stp).abs() <= 2, "unequally scaled rotated wet strip mismatch at ({},{y}): nat={nat} strip={stp}", 2 * i + 1);
        }
    }
    assert!(saw_empty && saw_filled, "unequally scaled rotated wet strip must span both empty and filled zones");
}

#[test]
fn blended_wet_stroke_mixes_alone_and_blends_once_over_the_layer() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushWetMix, ColorMixSpace, WetTransparency};

    let extent = [128u32, 64u32];
    let wet_style = |blend: BrushBlendMode, dilution: f32, pull: f32, transparency: WetTransparency| {
        let mut brush = wet_test_brush(
            BrushWetMix { dilution, pull, attack: 1.0, charge: 1.0, mix_space: ColorMixSpace::LinearRgb, transparency, ..Default::default() },
            BrushAccumulation::Flow,
        );
        (brush.diameter, brush.flow, brush.opacity, brush.rendering.blend_mode) = (32.0, 0.8, 1.0, blend);
        DabStyle::for_brush(&brush, StrokeTool::Brush)
    };
    let dab = |x: f32, r: f32, color: [f32; 4], flow: f32, dilution: f32, pull: f32, dist: f32| Dab {
        dilution, contact: [1.0, 0.0, dist, 1.0], material: [0.0, pull, 1.0, 0.0], ..make_dab([x, 32.0], r, color, flow, 1.0)
    };
    let max_diff = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        a.iter().zip(b).flat_map(|(p, q)| p.iter().zip(q).map(|(x, y)| (x - y).abs())).fold(0.0_f32, f32::max)
    };

    let paint = [0.5_f32, 0.5, 0.5, 1.0];
    let flat_base = [0.6_f32, 0.7, 0.5, 1.0];
    let flat_dab = make_dab([64.0, 32.0], 96.0, flat_base, 1.0, 1.0);
    let dabs: Vec<Dab> = (0..24).map(|i| dab(28.0 + i as f32 * 3.0, 16.0, paint, 0.8, 0.5, 0.7, i as f32 * 0.1)).collect();
    let mult_style = wet_style(BrushBlendMode::Multiply, 0.5, 0.7, WetTransparency::Fill);

    let clear = make_dab([64.0, 32.0], 64.0, [0.0, 0.0, 0.0, 1.0], 0.0, 1.0);
    let empty_normal = wet_stamp_over_base(clear, wet_style(BrushBlendMode::Normal, 0.5, 0.7, WetTransparency::Fill), &dabs);
    let empty_mult = wet_stamp_over_base(clear, mult_style.clone(), &dabs);
    assert!(max_diff(&empty_normal, &empty_mult) < 1e-4, "empty-layer Multiply must match Normal");

    let flat_px = wet_stamp_over_base(flat_dab, mult_style.clone(), &dabs);
    let mut darkened = false;
    for y in 24..40u32 {
        for x in 28..96u32 {
            let p = pixel_at(&flat_px, extent[0], x, y);
            for c in 0..3 {
                assert!(p[c] >= flat_base[c] * paint[c] - 3e-3, "({x},{y}) ch {c} below base*paint: {p:?}");
                darkened |= p[c] < flat_base[c] - 0.05;
            }
        }
    }
    assert!(darkened, "overlapping Multiply stamps must darken flat colored base");

    let (one_base, one_paint, one_flow) = ([0.8_f32, 0.6, 0.4, 1.0], [0.2_f32, 0.5, 0.8, 1.0], 0.6_f32);
    let mut one_style = wet_style(BrushBlendMode::Multiply, 0.0, 0.0, WetTransparency::Fill);
    one_style.wet_mix.charge_depletion = 0.1;
    let one_dab = dab(64.0, 20.0, one_paint, one_flow, 0.0, 0.0, 0.0);
    let one_ground = make_dab([64.0, 32.0], 96.0, one_base, 1.0, 1.0);
    let wet_c = pixel_at(&wet_stamp_over_base(one_ground, one_style, &[one_dab]), extent[0], 64, 32);
    let dry_c = pixel_at(&wet_stamp_over_base(one_ground, stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Multiply), &[one_dab]), extent[0], 64, 32);
    for c in 0..3 {
        let exp = one_base[c] * (1.0 - one_flow) + one_base[c] * one_paint[c] * one_flow;
        assert!((wet_c[c] - exp).abs() < 3e-3 && (wet_c[c] - dry_c[c]).abs() < 3e-3, "single stamp ch {c}: {wet_c:?} vs {dry_c:?}");
    }

    for (depth, space) in [
        (SampleDepth::U8, BlendSpace::Linear),
        (SampleDepth::U8, BlendSpace::Perceptual),
        (SampleDepth::F32, BlendSpace::Linear),
        (SampleDepth::F32, BlendSpace::Perceptual),
    ] {
        let color = DocumentColor { space: RgbSpace::Srgb, depth };
        let mut doc = doc_with_color(extent, color);
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().blend = space;
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let base_st = stamp_style(BrushAccumulation::Flow, 1.0, space, BrushBlendMode::Normal);
        submit_settled(&mut r, FramePacket {
            reset_layers: true, blend_space: space, dabs: &[flat_dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, base_st, extent)],
            ..packet(doc.scene(), extent)
        });
        let st = DabStyle { blend_space: space, ..mult_style.clone() };
        submit_ready(&mut r, FramePacket {
            blend_space: space, dabs: &dabs,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, st.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        let live = canonical_pixels(&mut r);
        submit_settled(&mut r, FramePacket {
            blend_space: space, dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, st, extent)],
            ..packet(doc.scene(), extent)
        });
        let merged = canonical_pixels(&mut r);
        assert!(max_diff(&live, &merged) < 2e-3, "live vs merged ({depth:?},{space:?})");
        let center = pixel_at(&merged, extent[0], 64, 32);
        for c in 0..3 {
            let floor = if space == BlendSpace::Perceptual {
                RgbSpace::Srgb.decode(RgbSpace::Srgb.encode(f64::from(flat_base[c])) * RgbSpace::Srgb.encode(f64::from(paint[c]))) as f32
            } else { flat_base[c] * paint[c] };
            assert!(center[c] >= floor - 5e-3 && center[c] < flat_base[c] - 0.05, "({depth:?},{space:?}) ch {c}: {center:?} floor {floor}");
        }
    }

    let right = [[64.0, 0.0], [128.0, 0.0], [128.0, 64.0], [64.0, 64.0]].map(|[x, y]| Point { x, y });
    let sel_px = wet_stamp_over_base(flat_dab, DabStyle { selection: Some(Arc::new(Selection::polygon(right.to_vec()).unwrap())), ..mult_style.clone() }, &dabs);
    let (sl, sr) = (pixel_at(&sel_px, extent[0], 44, 32), pixel_at(&sel_px, extent[0], 80, 32));
    assert!((0..3).all(|c| (sl[c] - flat_base[c]).abs() < 3e-3) && sr[0] < flat_base[0] - 0.05, "selection: {sl:?} / {sr:?}");

    let sym_dabs: Vec<Dab> = (0..10).flat_map(|i| {
        let a = dab(24.0 + i as f32 * 2.5, 12.0, paint, 0.8, 0.5, 0.7, i as f32 * 0.1);
        [a, Dab { center: Point { x: 128.0 - a.center.x, y: 32.0 }, ..a }]
    }).collect();
    let sym_st = DabStyle {
        symmetry: Some(layer_render::DabSymmetry {
            guide: layer_core::Symmetry { center: Point { x: 64.0, y: 32.0 }, axis: Point { x: 0.0, y: 1.0 }, mode: layer_core::SymmetryMode::Mirror, sections: 2 },
            placed: true,
        }),
        ..mult_style.clone()
    };
    let sym_px = wet_stamp_over_base(flat_dab, sym_st, &sym_dabs);
    let (yl, yr) = (pixel_at(&sym_px, extent[0], 34, 32), pixel_at(&sym_px, extent[0], 93, 32));
    assert!((0..4).all(|c| (yl[c] - yr[c]).abs() < 5e-3) && yl[0] < flat_base[0] - 0.05 && yl[0] >= flat_base[0] * paint[0] - 3e-3, "symmetry: {yl:?} / {yr:?}");

    let half_base = rgba8_source(extent, |x, _| if x < 64 { [180, 180, 180, 255] } else { [0, 0, 0, 0] });
    for (label, alpha_locked, transparency) in [("alpha_locked", true, WetTransparency::Fill), ("wet_keep", false, WetTransparency::Keep)] {
        let mut doc = paint_document(extent, label);
        paint_mut(&mut doc).base = Some(PaintBase::new(half_base.clone().into()));
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let st = DabStyle { alpha_locked, ..wet_style(BrushBlendMode::Multiply, 0.5, 0.7, transparency) };
        submit_settled(&mut r, FramePacket {
            reset_layers: true, dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, st, extent)],
            ..packet(doc.scene(), extent)
        });
        let px = canonical_pixels(&mut r);
        let (filled, empty) = (pixel_at(&px, extent[0], 44, 32), pixel_at(&px, extent[0], 84, 32));
        assert!(filled[3] > 0.99 && filled[0] < 0.42 && filled[0] > 0.20 && empty[3] < 1e-4, "{label}: {filled:?} / {empty:?}");
    }

    let mut mdoc = paint_document(extent, "wet-mult-mask");
    paint_mut(&mut mdoc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| [180, 180, 180, 255]).into()));
    let mut mask = reveal_all(extent, [0; 2]);
    mask.source.default_coverage = 0.0;
    set_mask(&mut mdoc, mask);
    let (tid, mtid) = (target(&mdoc), SourceTarget::Coverage(mask_snapshot(&mdoc).target));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket {
        reset_layers: true, dabs: &[make_dab([32.0, 32.0], 24.0, [1.0; 4], 1.0, 1.0)],
        dab_batches: &[make_batch(mtid, 1, DabBatchKind::Persistent, true, true, 0, 1, stamp_style(BrushAccumulation::Max, 1.0, BlendSpace::Linear, BrushBlendMode::Normal), extent)],
        ..packet(mdoc.scene(), extent)
    });
    submit_settled(&mut r, FramePacket {
        dabs: &dabs,
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, mult_style, extent)],
        ..packet(mdoc.scene(), extent)
    });
    let mpx = canonical_pixels(&mut r);
    let (shown, hidden) = (pixel_at(&mpx, extent[0], 36, 32), pixel_at(&mpx, extent[0], 84, 32));
    assert!(shown[3] > 0.99 && shown[0] < 0.42 && shown[0] > 0.20 && hidden[3] < 1e-4, "layer mask: {shown:?} / {hidden:?}");
}

pub(super) fn premul_srgb_u8(lin: [f32; 4]) -> [u8; 4] {
    let a = f64::from(lin[3].clamp(0.0, 1.0));
    let mut out = [0u8; 4];
    if a > 1e-5 {
        for c in 0..3 {
            let s = RgbSpace::Srgb.encode((f64::from(lin[c]) / a).clamp(0.0, 1.0));
            out[c] = (s * a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    out[3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
    out
}

fn reduce_linear_area(src_lin: &[[f32; 4]], [src_w, src_h]: [usize; 2], [dst_w, dst_h]: [usize; 2], want_rgba: bool) -> Vec<u8> {
    let (inv_kx, inv_ky) = (src_w as f64 / dst_w as f64, src_h as f64 / dst_h as f64);
    let area = inv_kx * inv_ky;
    let mut out = vec![0u8; dst_w * dst_h * if want_rgba { 4 } else { 1 }];
    for dy in 0..dst_h {
        let (ay, by) = (dy as f64 * inv_ky, (dy + 1) as f64 * inv_ky);
        let (y0, y1) = (ay.floor() as usize, (by.ceil() as usize).min(src_h));
        for dx in 0..dst_w {
            let (ax, bx) = (dx as f64 * inv_kx, (dx + 1) as f64 * inv_kx);
            let (x0, x1) = (ax.floor() as usize, (bx.ceil() as usize).min(src_w));
            let mut sum = [0.0f64; 4];
            for sy in y0..y1 {
                let wy = ((sy + 1) as f64).min(by) - (sy as f64).max(ay);
                for sx in x0..x1 {
                    let w = (((sx + 1) as f64).min(bx) - (sx as f64).max(ax)) * wy;
                    let p = src_lin[sy * src_w + sx];
                    for c in 0..4 { sum[c] += f64::from(p[c]) * w; }
                }
            }
            let avg = sum.map(|v| (v / area) as f32);
            if want_rgba {
                let dst = (dy * dst_w + dx) * 4;
                out[dst..dst + 4].copy_from_slice(&premul_srgb_u8(avg));
            } else {
                out[dy * dst_w + dx] = (avg[3].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }
    out
}

fn two_tone_ground_base(extent: [u32; 2], ground_lin: [f32; 4]) -> layer_core::authored::PaintBase {
    use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
    let a = f64::from(ground_lin[3].clamp(0.0, 1.0));
    let enc = |v: f32| if a > 1e-5 { (RgbSpace::Srgb.encode((f64::from(v) / a).clamp(0.0, 1.0)) * 65535.0).round() as u16 } else { 0 };
    let left_u16 = [enc(ground_lin[0]), enc(ground_lin[1]), enc(ground_lin[2]), (a * 65535.0).round() as u16];
    let mut builder = SourceBuilder::new(
        extent,
        SourceInterpretation { channels: SourceChannels::Rgba, depth: layer_core::color::SampleDepth::U16, profile: Default::default(), profile_assumed: false },
        1 << 25,
    ).unwrap();
    let row: Vec<u8> = (0..extent[0])
        .flat_map(|x| if x < extent[0] / 2 { left_u16 } else { [0u16; 4] }.into_iter().flat_map(u16::to_le_bytes))
        .collect();
    for _ in 0..extent[1] { builder.push_row(&row).unwrap(); }
    layer_core::authored::PaintBase::new(std::sync::Arc::new(builder.finish().unwrap()).into())
}

fn region_pad_errors(
    strip: &[u8], reference: &[u8], [w, h]: [usize; 2], channels: usize, ground_left: Option<[u8; 4]>, x_range: std::ops::Range<usize>,
) -> (f64, f64, usize) {
    let mut diffs = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut union = 0usize;
    for y in 0..h {
        for x in x_range.clone() {
            let i = (y * w + x) * channels;
            let base = if x < w / 2 { ground_left.unwrap_or([0; 4]) } else { [0; 4] };
            if (0..channels).all(|c| strip[i + c] == base[c] && reference[i + c] == base[c]) { continue; }
            union += 1;
            for c in 0..channels { diffs[c].push(strip[i + c].abs_diff(reference[i + c])); }
        }
    }
    if union == 0 { return (0.0, 0.0, 0); }
    let (mut mae, mut p99) = (0.0f64, 0.0f64);
    for d in &mut diffs[..channels] {
        d.sort_unstable();
        mae = mae.max(d.iter().map(|&v| f64::from(v)).sum::<f64>() / d.len() as f64);
        p99 = p99.max(f64::from(d[((d.len() - 1) * 99) / 100]));
    }
    (mae, p99, union)
}

#[test]
fn pad_strip_matches_independently_reduced_canvas_stroke() {
    use layer_core::{
        BrushCombine, BrushCurve, BrushMapping, BrushSensor, BrushSnapshot, BrushTarget,
        DefaultBrushPreset as P, DocumentNames, PortableId, StrokeTool, default_brush,
    };
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, ViewTransform, input_queue};
    use layer_render::ViewState;

    const LIGHT: [f32; 4] = [0.0, 0.0, 0.0, 0.12];
    const DARK: [f32; 4] = [0.15, 0.15, 0.15, 0.15];
    let (src, dst) = ([2680u32, 320u32], [672u32, 80u32]);
    let make_doc = |ground: Option<[f32; 4]>| {
        let mut doc = Document::new(PortableId::random(), src[0], src[1], DocumentNames { paint: "Paint".into(), paper: "Paper".into() });
        let color = doc.composition().color;
        let scene = doc.scene();
        let backdrop = *scene.constant_backdrop().first().unwrap();
        let effect = scene.effect(backdrop).unwrap();
        let key = effect.program.constant_color.as_deref().unwrap();
        let idx = effect.program.parameters.iter().position(|p| p.key.as_ref() == key).unwrap();
        let layer_core::OccurrenceContent::Effect(eh) = scene.occurrence(backdrop).unwrap().content else { unreachable!() };
        doc.artwork.effects.get_mut(eh).unwrap().values[idx] =
            layer_core::EffectValue::Color(layer_core::color::RgbColor::from_linear(color.space, [0.0; 4]).unwrap());
        if let Some(g) = ground {
            let Some(SourceTarget::Paint(handle)) = doc.working.target else { unreachable!() };
            doc.artwork.paint.get_mut(handle).unwrap().base = Some(two_tone_ground_base(src, g));
        }
        doc
    };

    let mut colored_dry = default_brush(P::Crosshatch);
    colored_dry.color_rgba_linear = [0.62, 0.14, 0.08, 1.0];
    colored_dry.color_dynamics.secondary_color_rgba_linear = [0.06, 0.34, 0.72, 1.0];
    let pic_asset = AssetId::from("test:pad-color-tip");
    let pic_pixels: Vec<u8> = (0..32 * 32).flat_map(|i| {
        let (x, y) = ((i % 32) as f32 - 15.5, (i / 32) as f32 - 15.5);
        let a = if x.hypot(y) < 14.0 { 255 } else { 0 };
        if x < 0.0 { [210, 60, 40, a] } else { [40, 130, 220, a] }
    }).collect();
    colored_dry.tip = BrushTip::Mask(pic_asset.clone());
    colored_dry.tip_colors = std::sync::Arc::from([Some(layer_core::PictureColor::Picture)]);
    let wet_case = |p: P, primary: [f32; 4], sec: Option<[f32; 4]>| {
        let mut b = default_brush(p);
        b.color_rgba_linear = primary;
        if let Some(s) = sec { b.color_dynamics.secondary_color_rgba_linear = s; }
        b
    };
    let dry_case = |p: P| {
        let mut b = default_brush(p);
        b.color_rgba_linear = [0.012, 0.012, 0.014, 1.0];
        b
    };

    let mut mix_as_one = default_brush(P::Paintbrush);
    mix_as_one.diameter = 48.0;
    mix_as_one.hardness = 0.85;
    mix_as_one.spacing = 0.12;
    mix_as_one.opacity = 1.0;
    mix_as_one.flow = 1.0;
    mix_as_one.grain = None;
    mix_as_one.rendering.accumulation = BrushAccumulation::Flow;
    mix_as_one.color_rgba_linear = [0.12, 0.28, 0.78, 1.0];
    mix_as_one.wet_mix = layer_core::BrushWetMix {
        charge: 0.25,
        dilution: 0.5,
        pull: 0.85,
        attack: 1.0,
        mix_space: layer_core::ColorMixSpace::Classic,
        mix_as_one: true,
        ..Default::default()
    };

    let mut mix_as_one_imported = wet_case(P::HogFlat, [0.16, 0.34, 0.72, 1.0], None);
    mix_as_one_imported.spacing = 0.03;
    mix_as_one_imported.opacity = 1.0;
    mix_as_one_imported.flow = 1.0;
    mix_as_one_imported.rendering.accumulation = BrushAccumulation::Flow;
    mix_as_one_imported.grain = mix_as_one_imported.grain.map(|mut g| { g.placement = layer_core::GrainPlacement::PerStroke; g });
    mix_as_one_imported.wet_mix = layer_core::BrushWetMix {
        charge: 0.25,
        dilution: 0.67,
        pull: 5.0 / 6.0,
        attack: 1.0,
        mix_space: layer_core::ColorMixSpace::Classic,
        mix_as_one: true,
        ..Default::default()
    };
    mix_as_one_imported.mappings = Arc::from([
        BrushMapping {
            sensor: BrushSensor::Pressure, target: BrushTarget::Deposit, combine: BrushCombine::Multiply,
            input_min: 0.0, input_max: 1.0, output_scale: 0.75, output_bias: 0.25, curve: BrushCurve::LINEAR, rule: None,
        },
        BrushMapping {
            sensor: BrushSensor::Pressure, target: BrushTarget::Dilution, combine: BrushCombine::Multiply,
            input_min: 0.0, input_max: 1.0, output_scale: -0.33, output_bias: 1.0, curve: BrushCurve::LINEAR, rule: None,
        },
    ]);

    let mut oil_sp02 = wet_case(P::HogFlat, [0.12, 0.28, 0.78, 1.0], None);
    oil_sp02.spacing = 0.02;
    let mut dl_12 = wet_case(P::DoubleLoadedAcrylicFlat, [0.08, 0.24, 0.74, 1.0], Some([0.95, 0.48, 0.04, 1.0]));
    dl_12.spacing = 0.012;

    let cases: [(&str, BrushSnapshot, Option<[f32; 4]>, bool); 18] = [
        ("DryScript", dry_case(P::DryScript), None, false),
        ("Rake", dry_case(P::Rake), None, false),
        ("ParallelLines", dry_case(P::ParallelLines), None, false),
        ("DryFlat", dry_case(P::DryFlat), None, false),
        ("Crosshatch", dry_case(P::Crosshatch), None, false),
        ("ColoredDryTip", colored_dry, None, true),
        ("OilPaint_light", wet_case(P::HogFlat, [0.12, 0.28, 0.78, 1.0], None), Some(LIGHT), true),
        ("OilPaint_sp02", oil_sp02, Some(LIGHT), true),
        ("OilPaint_dark", wet_case(P::HogFlat, [0.82, 0.55, 0.12, 1.0], None), Some(DARK), true),
        ("OilStick", wet_case(P::OilStick, [0.68, 0.16, 0.12, 1.0], None), Some(LIGHT), true),
        ("Gouache", wet_case(P::GouacheFlat, [0.14, 0.45, 0.22, 1.0], None), Some(LIGHT), true),
        ("SoftLayeredGouache", wet_case(P::SoftLayeredGouache, [0.42, 0.18, 0.62, 1.0], None), Some(LIGHT), true),
        ("PaintingKnife", wet_case(P::PaintingKnife, [0.72, 0.32, 0.10, 1.0], None), Some(LIGHT), true),
        ("DoubleLoadedAcrylicFlat", wet_case(P::DoubleLoadedAcrylicFlat, [0.08, 0.24, 0.74, 1.0], Some([0.95, 0.48, 0.04, 1.0])), Some(LIGHT), true),
        ("DoubleLoaded_12", dl_12, Some(LIGHT), true),
        ("OilFineRound", wet_case(P::OilFineRound, [0.15, 0.36, 0.64, 1.0], None), Some(LIGHT), true),
        ("ClipMixAsOne", mix_as_one, Some(LIGHT), true),
        ("ClipMixAsOne_imported", mix_as_one_imported, Some(LIGHT), true),
    ];

    let doc0 = make_doc(None);
    let color = doc0.composition().color;
    let pic_src = layer_core::ProjectAsset::from_packed([32, 32], PixelFormat::Rgba8Unorm, pic_pixels.into()).unwrap();
    let mut r_canvas = WgpuRasterizer::new_native_headless(color).unwrap();
    r_canvas.prepare_project_asset(&pic_asset, pic_src.clone()).unwrap();
    let view = ViewState { width_px: src[0], height_px: src[1], document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0] };
    let (mut input, consumer) = input_queue(16_384);
    let mut engine = CanvasEngine::new(r_canvas, doc0, consumer, view, ViewTransform::IDENTITY).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    engine.render_frame().unwrap();
    engine.backend_mut().wait_idle().unwrap();
    let mut r_strip = WgpuRasterizer::new_native_headless(color).unwrap();
    r_strip.prepare_project_asset(&pic_asset, pic_src).unwrap();

    let (mut seq, mut total_events, mut req_id, mut failures) = (0u64, 0u64, 9_100u64, Vec::new());
    for (idx, (label, brush, ground, want_rgba)) in cases.into_iter().enumerate() {
        if idx > 0 {
            engine.replace_document_idle(make_doc(ground));
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
        }
        let preview = layer_ui::BrushPreview::for_diameter(brush.diameter);
        let mut stroke_brush = brush.clone();
        let events = layer_ui::swatch_stroke(&preview, &mut stroke_brush, [src[0] as f32, src[1] as f32]);
        let (resolved, _, dabs, _) = engine
            .resolve_preview_stroke(&stroke_brush, &events, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], 1.0, false, None)
            .unwrap();
        let paper = resolved.needs_document_paper().then(|| {
            let doc = engine.document();
            layer_core::paper::PaperBinding { surface: doc.paper(doc.working.target).into(), target_offset: [0; 2] }
        });
        let mut style = DabStyle::for_brush(&resolved, StrokeTool::Brush);
        style.blend_space = engine.document().composition().blend;
        style.paper = paper;

        engine.set_brush(stroke_brush).unwrap();
        engine.set_tool(StrokeTool::Brush);
        let count = events.len() as u64;
        for (i, mut ev) in events.into_iter().enumerate() {
            seq += 1;
            ev.sequence = seq;
            input.push(ev).unwrap();
            if i % 8 == 0 || i + 1 == count as usize { engine.render_frame().unwrap(); }
        }
        total_events += count;
        let deadline = Instant::now() + Duration::from_secs(180);
        while engine.metrics().input_events < total_events || engine.has_pending_input() || engine.has_pending_document_edits() {
            assert!(Instant::now() < deadline, "{label}: canvas stroke timed out");
            engine.render_frame().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        engine.render_frame().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        let reference = reduce_linear_area(&canonical_pixels(engine.backend_mut()), [src[0] as usize, src[1] as usize], [dst[0] as usize, dst[1] as usize], want_rgba);

        req_id += 1;
        crate::test_support::take_brush_stamp_pairs();
        let req = BrushStampRequest { style, dabs, bounds: Rect::from_extent(src), shape_strength: None, size: dst, colored_ground: ground, pad: true };
        let strip = stamp_preview_readback(&mut r_strip, req, req_id);
        let pairs = crate::test_support::take_brush_stamp_pairs();
        let channels = if want_rgba { 4usize } else { 1usize };
        assert_eq!(([strip.width, strip.height], strip.stride), (dst, dst[0] * channels as u32), "{label}");
        assert!(!pairs.is_empty() && pairs[0] <= layer_render::MAX_STAMP_PAIRS_PER_SUBMISSION, "{label}: {pairs:?}");

        let (w, h) = (dst[0] as usize, dst[1] as usize);
        let ground_u8 = ground.map(premul_srgb_u8);
        if let Some(g) = ground_u8 {
            let corner_l = &strip.bytes[0..4];
            let corner_r = &strip.bytes[(w - 1) * 4..w * 4];
            assert!((0..4).all(|c| corner_l[c].abs_diff(g[c]) <= 1), "{label}: left corner {corner_l:?} vs {g:?}");
            assert_eq!(corner_r, &[0; 4], "{label}: right corner {corner_r:?}");
        }
        for (region, range) in [("L", 0..w / 2), ("R", w / 2..w), ("LE", 0..w / 3), ("RE", (w * 2) / 3..w)] {
            let (mae, p99, union) = region_pad_errors(&strip.bytes, &reference, [w, h], channels, ground_u8, range);
            if mae > 1.0 || p99 > 3.0 {
                failures.push(format!("{label}/{region}: mae={mae:.3} p99={p99:.1} (union={union})"));
            }
        }
    }
    assert!(failures.is_empty(), "strip diverged from reduced canvas:\n{}", failures.join("\n"));
}

#[test]
fn mix_as_one_matches_measured_tablet_square_and_crossing() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::color::RgbSpace;
    use layer_core::{AssetId, BrushTip, BrushWetMix, ColorMixSpace};

    #[derive(Clone, Copy)]
    enum Ground { White, Clear, HalfWhite }
    #[derive(Clone, Copy)]
    enum Metric { StraightR, Alpha, OverWhiteR, OverWhiteG }

    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let sq_id = AssetId::from("test:mix-one-square");
    r.upload_mask(&sq_id, 64, 64, 64, &vec![255u8; 64 * 64]).unwrap();

    let srgb_lin = |rgb: [u8; 3]| [
        RgbSpace::Srgb.decode(f64::from(rgb[0]) / 255.0) as f32,
        RgbSpace::Srgb.decode(f64::from(rgb[1]) / 255.0) as f32,
        RgbSpace::Srgb.decode(f64::from(rgb[2]) / 255.0) as f32,
        1.0,
    ];
    let blue = srgb_lin([32, 96, 192]);
    let pull_for = |stretch: f32| (20.0 * stretch) / (1.0 + 20.0 * stretch);

    let run = |r: &mut WgpuRasterizer, extent: [u32; 2], base: Option<PaintBase>, style: DabStyle, dabs: &[Dab]| {
        let mut doc = paint_document(extent, "mix-one-tablet");
        paint_mut(&mut doc).base = base;
        let tid = target(&doc);
        submit_settled(r, FramePacket {
            reset_layers: true,
            dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
            ..packet(doc.scene(), extent)
        });
        canonical_pixels(r)
    };

    let sample = |px: &[[f32; 4]], width: u32, xs: std::ops::Range<u32>, ys: std::ops::Range<u32>, metric: Metric| -> f64 {
        let mut total = 0.0;
        let mut count = 0u32;
        for y in ys {
            for x in xs.clone() {
                let p = pixel_at(px, width, x, y);
                let a = f64::from(p[3].clamp(0.0, 1.0));
                let ch = |i: usize| if a > 1e-6 { RgbSpace::Srgb.encode((f64::from(p[i]) / a).clamp(0.0, 1.0)) } else { 0.0 };
                total += 255.0 * match metric {
                    Metric::StraightR => ch(0),
                    Metric::Alpha => a,
                    Metric::OverWhiteR => (1.0 - a) + ch(0) * a,
                    Metric::OverWhiteG => (1.0 - a) + ch(1) * a,
                };
                count += 1;
            }
        }
        total / f64::from(count)
    };

    let sq_extent = [1024u32, 192u32];
    let k_10 = pull_for(0.1);
    struct Case<'a>(&'a str, Ground, f32, f32, bool, &'a [(u32, Metric, f64, f64)]);
    let square_cases = [
        Case("50/50/10 tap white", Ground::White, 0.5, 0.5, false, &[(0, Metric::StraightR, 228.0, 2.0)]),
        Case("50/50/10 tap clear", Ground::Clear, 0.5, 0.5, false, &[(0, Metric::Alpha, 128.0, 2.0)]),
        Case("50/50/10 tap half-white", Ground::HalfWhite, 0.5, 0.5, false, &[(0, Metric::StraightR, 202.0, 2.0), (0, Metric::Alpha, 191.0, 2.0)]),
        Case("50/50/10 line white", Ground::White, 0.5, 0.5, true, &[
            (0, Metric::StraightR, 139.0, 3.0), (60, Metric::StraightR, 107.0, 3.0), (150, Metric::StraightR, 86.0, 3.0),
            (300, Metric::StraightR, 78.0, 3.0), (500, Metric::StraightR, 76.0, 3.0), (740, Metric::StraightR, 76.0, 3.0),
        ]),
        Case("50/50/10 line clear", Ground::Clear, 0.5, 0.5, true, &[
            (0, Metric::Alpha, 224.0, 3.0), (60, Metric::Alpha, 241.0, 3.0), (150, Metric::Alpha, 244.0, 3.0),
            (300, Metric::Alpha, 245.0, 3.0), (500, Metric::Alpha, 245.0, 3.0), (740, Metric::Alpha, 245.0, 3.0),
        ]),
        Case("100/50/10 tap white", Ground::White, 1.0, 0.5, false, &[(0, Metric::StraightR, 144.0, 3.0)]),
        Case("50/100/10 tap clear", Ground::Clear, 0.5, 1.0, false, &[(0, Metric::Alpha, 255.0, 3.0)]),
        Case("50/100/10 line half-white start", Ground::HalfWhite, 0.5, 1.0, true, &[(0, Metric::StraightR, 120.0, 3.0)]),
    ];

    for Case(label, ground, amount, density, long_line, checks) in square_cases {
        let charge = amount * amount;
        let dilution = 1.0 - density;
        let mut brush = wet_test_brush(
            BrushWetMix { charge, dilution, pull: k_10, mix_space: ColorMixSpace::Classic, mix_as_one: true, ..Default::default() },
            BrushAccumulation::Flow,
        );
        brush.tip = BrushTip::Mask(sq_id.clone());
        (brush.diameter, brush.spacing, brush.flow, brush.opacity, brush.color_rgba_linear) = (150.0, 0.04, 1.0, 1.0, blue);
        let base = match ground {
            Ground::White => Some(PaintBase::new(rgba8_source(sq_extent, |_, _| [255, 255, 255, 255]).into())),
            Ground::Clear => None,
            Ground::HalfWhite => Some(PaintBase::new(rgba8_source(sq_extent, |_, _| [255, 255, 255, 127]).into())),
        };
        let n = if long_line { 134usize } else { 1 };
        let dabs: Vec<Dab> = (0..n).map(|i| Dab {
            dilution,
            contact: [1.0, 0.0, i as f32 * 0.04, 1.0],
            material: [0.0, k_10, charge, 0.0],
            ..make_dab([100.0 + i as f32 * 6.0, 96.0], 75.0, blue, 1.0, 1.0)
        }).collect();
        let px = run(&mut r, sq_extent, base, DabStyle::for_brush(&brush, StrokeTool::Brush), &dabs);
        for &(offset, metric, expected, tol) in checks {
            let cx = 100 + offset;
            let got = sample(&px, sq_extent[0], (cx - 10)..(cx + 10), 86..106, metric);
            assert!((got - expected).abs() <= tol, "measured tablet square {label} +{offset}: got {got:.2}, expected {expected:.2} ± {tol}");
        }
    }

    let d05_extent = [1088u32, 96u32];
    let k_50 = pull_for(0.5);
    let mut d05_brush = wet_test_brush(
        BrushWetMix { charge: 0.25, dilution: 0.5, pull: k_50, mix_space: ColorMixSpace::Classic, mix_as_one: true, ..Default::default() },
        BrushAccumulation::Flow,
    );
    (d05_brush.diameter, d05_brush.spacing, d05_brush.flow, d05_brush.opacity, d05_brush.color_rgba_linear) = (40.0, 0.4, 1.0, 1.0, [0.0, 0.0, 0.0, 1.0]);
    let d05_base = PaintBase::new(rgba8_source(d05_extent, |x, _| if (781..900).contains(&x) { [255, 0, 0, 255] } else { [0, 0, 0, 0] }).into());
    let d05_dabs: Vec<Dab> = (0..=53).map(|i| Dab {
        dilution: 0.5,
        contact: [1.0, 0.0, i as f32 * 0.4, 1.0],
        material: [0.0, k_50, 0.25, 0.0],
        ..make_dab([150.5 + i as f32 * 16.0, 48.0], 20.0, [0.0, 0.0, 0.0, 1.0], 1.0, 1.0)
    }).collect();
    let d05_px = run(&mut r, d05_extent, Some(d05_base), DabStyle::for_brush(&d05_brush, StrokeTool::Brush), &d05_dabs);
    for &(x, metric, expected, tol) in &[(890u32, Metric::OverWhiteG, 54.0, 4.0), (950u32, Metric::OverWhiteR, 110.0, 4.0)] {
        let got = sample(&d05_px, d05_extent[0], x..(x + 1), 44..52, metric);
        assert!((got - expected).abs() <= tol, "measured tablet D05 x{x}: got {got:.2}, expected {expected:.2} ± {tol}");
    }
}

#[test]
fn mix_as_one_supports_split_copies_selection_and_preview_strip() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{AssetId, BrushTip, BrushWetMix, ColorMixSpace};

    let make_style = |tip: BrushTip, diam: f32, pull: f32| {
        let mut brush = wet_test_brush(
            BrushWetMix { charge: 0.25, dilution: 0.5, pull, mix_space: ColorMixSpace::Classic, mix_as_one: true, ..Default::default() },
            BrushAccumulation::Flow,
        );
        brush.tip = tip;
        (brush.diameter, brush.spacing, brush.flow, brush.opacity) = (diam, 0.05, 1.0, 1.0);
        DabStyle::for_brush(&brush, StrokeTool::Brush)
    };
    let make_wet_dab = |x: f32, y: f32, radius: f32, color: [f32; 4], pull: f32, dist: f32| Dab {
        dilution: 0.5,
        contact: [1.0, 0.0, dist, 1.0],
        material: [0.0, pull, 0.25, 0.0],
        ..make_dab([x, y], radius, color, 1.0, 1.0)
    };
    let max_u8_diff = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        a.iter().zip(b).map(|(&p, &q)| {
            let (pu, qu) = (premul_srgb_u8(p), premul_srgb_u8(q));
            (0..4).map(|c| pu[c].abs_diff(qu[c])).max().unwrap_or(0)
        }).max().unwrap_or(0)
    };

    let sq_id = AssetId::from("test:mix-one-split-sq");
    let sq_mask = vec![255u8; 64 * 64];
    let split_ext = [256u32, 192u32];
    let split_base = rgba8_source(split_ext, |x, _| if x < 128 { [220, 40, 30, 255] } else { [0, 0, 0, 0] });
    let split_style = make_style(BrushTip::Mask(sq_id.clone()), 150.0, 0.75);
    let split_dabs: Vec<Dab> = (0..12).map(|i| make_wet_dab(80.0 + i as f32 * 8.0, 96.0, 75.0, [0.0, 0.2, 0.8, 1.0], 0.75, i as f32 * 0.05)).collect();
    let run_split = |splits: &[std::ops::Range<usize>]| {
        let mut doc = paint_document(split_ext, "mix-one-split");
        paint_mut(&mut doc).base = Some(PaintBase::new(split_base.clone().into()));
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        r.upload_mask(&sq_id, 64, 64, 64, &sq_mask).unwrap();
        for (idx, range) in splits.iter().enumerate() {
            submit_settled(&mut r, FramePacket {
                reset_layers: idx == 0,
                dabs: &split_dabs[range.clone()],
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, idx == 0, idx + 1 == splits.len(), 0, range.len() as u32, split_style.clone(), split_ext)],
                ..packet(doc.scene(), split_ext)
            });
        }
        canonical_pixels(&mut r)
    };
    let split_diff = max_u8_diff(&run_split(std::slice::from_ref(&(0..12))), &run_split(&[0..4, 4..8, 8..12]));
    assert!(split_diff <= 1, "split batches must match whole stroke within 1/255, got {split_diff}");

    let ext = [128u32, 64u32];
    let sym_dabs: Vec<Dab> = (0..10).flat_map(|i| {
        let a = make_wet_dab(20.0 + i as f32 * 3.0, 32.0, 12.0, [0.0, 0.0, 1.0, 1.0], 0.8, i as f32 * 0.1);
        [a, Dab { center: Point { x: 128.0 - a.center.x, y: 32.0 }, ..a }]
    }).collect();
    let sym_style = DabStyle {
        symmetry: Some(layer_render::DabSymmetry {
            guide: layer_core::Symmetry { center: Point { x: 64.0, y: 32.0 }, axis: Point { x: 0.0, y: 1.0 }, mode: layer_core::SymmetryMode::Mirror, sections: 2 },
            placed: true,
        }),
        ..make_style(BrushTip::AnalyticEllipse, 24.0, 0.8)
    };
    let sym_px = wet_stamp_over_base(make_dab([64.0, 32.0], 96.0, [1.0; 4], 1.0, 1.0), sym_style, &sym_dabs);
    let (yl, yr) = (pixel_at(&sym_px, ext[0], 34, 32), pixel_at(&sym_px, ext[0], 93, 32));
    assert!((0..4).all(|c| (yl[c] - yr[c]).abs() < 5e-3) && yl[0] < 0.7 && yl[2] > 0.8, "symmetry copies: {yl:?} / {yr:?}");

    let mut sel_doc = paint_document(ext, "mix-one-sel");
    paint_mut(&mut sel_doc).base = Some(PaintBase::new(rgba8_source(ext, |x, _| if x < 64 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).into()));
    let sel_tid = target(&sel_doc);
    let right = [[64.0, 0.0], [128.0, 0.0], [128.0, 64.0], [64.0, 64.0]].map(|[x, y]| Point { x, y });
    let sel_style = DabStyle { selection: Some(Arc::new(Selection::polygon(right.to_vec()).unwrap())), ..make_style(BrushTip::AnalyticEllipse, 24.0, 0.8) };
    let sel_dabs: Vec<Dab> = (0..18).map(|i| make_wet_dab(40.0 + i as f32 * 3.0, 32.0, 12.0, [0.0, 0.0, 1.0, 1.0], 0.8, i as f32 * 0.1)).collect();
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r, FramePacket {
        reset_layers: true,
        dabs: &sel_dabs,
        dab_batches: &[make_batch(sel_tid, 1, DabBatchKind::Persistent, true, true, 0, sel_dabs.len() as u32, sel_style, ext)],
        ..packet(sel_doc.scene(), ext)
    });
    let sel_px = canonical_pixels(&mut r);
    let (sl, sr) = (pixel_at(&sel_px, ext[0], 48, 32), pixel_at(&sel_px, ext[0], 72, 32));
    assert!(sl[0] > 0.99 && sl[2] < 0.01 && sr[0] < 0.01 && sr[2] > 0.99, "selection must block deposit and pickup across boundary: {sl:?} / {sr:?}");

    let preview_dabs: Vec<Dab> = (0..48).map(|i| make_wet_dab(16.0 + i as f32 * 2.0, 16.0, 10.0, [0.0, 0.0, 1.0, 1.0], 0.85, i as f32 * 0.1)).collect();
    let strip = stamp_preview_readback(&mut r, BrushStampRequest {
        style: make_style(BrushTip::AnalyticEllipse, 20.0, 0.85),
        dabs: preview_dabs,
        bounds: Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 128.0, y: 32.0 } },
        shape_strength: None,
        size: [128, 32],
        colored_ground: Some([1.0, 0.0, 0.0, 1.0]),
        pad: false,
    }, 901);
    let px_at = |x: usize| { let o = (16 * strip.width as usize + x) * 4; [strip.bytes[o], strip.bytes[o + 1], strip.bytes[o + 2], strip.bytes[o + 3]] };
    let (p_left, p_near, p_far) = (px_at(48), px_at(74), px_at(104));
    assert!(p_left[0] > 80 && p_left[2] > 60 && p_near[0] > 30 && p_near[0] > p_far[0] && p_near[3] > 120,
        "preview strip must carry mixed ground color across midpoint: left={p_left:?} near={p_near:?} far={p_far:?}");
}

#[test]
fn mix_as_one_pickup_skips_narrow_tip_gaps_and_matches_full_picture_mean() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{AssetId, BrushTip, BrushWetMix, ColorMixSpace};

    let extent = [128u32, 128u32];
    let base = rgba8_source(extent, |x, _| if x < 64 { [255, 255, 255, 255] } else { [0, 0, 0, 0] });
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();

    let cases: &[(&str, u32, f32, u32, u32, f32)] = &[
        ("128_gap1", 128, 48.0, 2, 1, 1.0 / 3.0),
        ("1024_gap2", 1024, 50.0, 4, 2, 1.0 / 3.0),
        ("1024_thin2of16", 1024, 50.0, 16, 2, 1.0 / 9.0),
    ];

    for &(name, side, diam, period, solid_rows, expected) in cases {
        let mut mask = vec![0u8; (side * side) as usize];
        for y in 0..side {
            for x in 0..side {
                if x >= side / 2 || (y % period) < solid_rows {
                    mask[(y * side + x) as usize] = 255;
                }
            }
        }
        let tip_id = AssetId::from(format!("test:mix-one-gap-{name}").as_str());
        r.upload_mask(&tip_id, side, side, side, &mask).unwrap();

        let mut brush = wet_test_brush(
            BrushWetMix { charge: 0.0, dilution: 1.0, pull: 0.0, mix_space: ColorMixSpace::Classic, mix_as_one: true, ..Default::default() },
            BrushAccumulation::Flow,
        );
        brush.tip = BrushTip::Mask(tip_id);
        (brush.diameter, brush.spacing, brush.flow, brush.opacity, brush.color_rgba_linear) = (diam, 0.1, 1.0, 1.0, [1.0; 4]);
        let dab = Dab {
            dilution: 1.0,
            contact: [1.0, 0.0, 0.0, 1.0],
            material: [0.0; 4],
            ..make_dab([64.0, 64.0], diam * 0.5, [1.0; 4], 1.0, 1.0)
        };
        let mut doc = paint_document(extent, name);
        paint_mut(&mut doc).base = Some(PaintBase::new(base.clone().into()));
        let tid = target(&doc);
        submit_settled(&mut r, FramePacket {
            reset_layers: true,
            dabs: &[dab],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, DabStyle::for_brush(&brush, StrokeTool::Brush), extent)],
            ..packet(doc.scene(), extent)
        });
        let px = canonical_pixels(&mut r);
        let got = pixel_at(&px, extent[0], 76, 64)[3];
        assert!(
            (got - expected).abs() <= 0.01,
            "{name} ({side}px tip at {diam}px): got mean alpha {got:.4}, expected {expected:.4} ± 0.01"
        );
    }
}

#[test]
fn mix_as_one_walk_matches_across_submit_cuts_tips_and_sizes() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{AssetId, BrushTip, BrushWetMix, ColorMixSpace};

    let mask: Vec<u8> = (0..64 * 64)
        .map(|i| {
            let (x, y) = ((i % 64) as f32 - 31.5, (i / 64) as f32 - 31.5);
            if x * x + y * y > 30.0 * 30.0 || ((i / 64) % 5 == 0 && (i % 64) % 3 == 0) { 0 } else { 230 }
        })
        .collect();
    let tip_id = AssetId::from("test:mix-one-walk-cuts");
    let max_u8_diff = |a: &[[f32; 4]], b: &[[f32; 4]]| {
        a.iter().zip(b).map(|(&p, &q)| {
            let (pu, qu) = (premul_srgb_u8(p), premul_srgb_u8(q));
            (0..4).map(|c| pu[c].abs_diff(qu[c])).max().unwrap_or(0)
        }).max().unwrap_or(0)
    };

    for (size_label, diam, extent, start_x, step_x) in [
        ("20px", 20.0_f32, [128u32, 64u32], 24.0_f32, 3.0_f32),
        ("300px", 300.0_f32, [512u32, 384u32], 170.0_f32, 10.0_f32),
    ] {
        let checks = rgba8_source(extent, |x, y| {
            if ((x / 32) ^ (y / 32)) & 1 == 0 { [230, 48, 32, 255] } else { [245, 245, 245, 255] }
        });
        for (tip_label, is_picture) in [("picture", true), ("round", false)] {
            let mut brush = wet_test_brush(
                BrushWetMix { charge: 0.35, dilution: 0.45, pull: 0.85, mix_space: ColorMixSpace::Classic, mix_as_one: true, ..Default::default() },
                BrushAccumulation::Flow,
            );
            brush.tip = if is_picture { BrushTip::Mask(tip_id.clone()) } else { BrushTip::AnalyticEllipse };
            (brush.diameter, brush.spacing, brush.flow, brush.opacity, brush.hardness) = (diam, 0.05, 0.65, 1.0, 0.7);
            let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
            let cy = extent[1] as f32 * 0.5;
            let dabs: Vec<Dab> = (0..16)
                .map(|i| Dab {
                    dilution: 0.45,
                    contact: [1.0, 0.0, i as f32 * step_x / diam, 1.0],
                    material: [0.0, 0.85, 0.35, 0.0],
                    ..make_dab([start_x + i as f32 * step_x, cy], diam * 0.5, [0.05, 0.25, 0.85, 1.0], 0.65, 0.7)
                })
                .collect();
            for (ground_label, has_checks) in [("checks", true), ("clear", false)] {
                let run = |cuts: &[std::ops::Range<usize>]| {
                    let mut doc = paint_document(extent, "mix-one-walk-cuts");
                    if has_checks { paint_mut(&mut doc).base = Some(PaintBase::new(checks.clone().into())); }
                    let tid = target(&doc);
                    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
                    let mut run_style = style.clone();
                    if is_picture {
                        r.upload_mask(&tip_id, 64, 64, 64, &mask).unwrap();
                        run_style.tip_bounds = run_style.ink_bounds(|id| r.tip_bounds(id));
                    }
                    for (idx, range) in cuts.iter().enumerate() {
                        submit_settled(&mut r, FramePacket {
                            reset_layers: idx == 0,
                            dabs: &dabs[range.clone()],
                            dab_batches: &[make_batch(
                                tid, 1, DabBatchKind::Persistent, idx == 0, idx + 1 == cuts.len(),
                                0, range.len() as u32, run_style.clone(), extent,
                            )],
                            ..packet(doc.scene(), extent)
                        });
                    }
                    canonical_pixels(&mut r)
                };
                let one = run(std::slice::from_ref(&(0..16)));
                let singles: Vec<_> = (0..16).map(|i| i..i + 1).collect();
                let diff_single = max_u8_diff(&one, &run(&singles));
                let diff_uneven = max_u8_diff(&one, &run(&[0..1, 1..4, 4..5, 5..11, 11..16]));
                assert!(
                    diff_single <= 1 && diff_uneven <= 1,
                    "{size_label} {tip_label} {ground_label}: single diff={diff_single}/255 uneven diff={diff_uneven}/255"
                );
            }
        }
    }
}

#[test]
fn mix_as_one_walk_pickup_matches_full_average_on_dot_screen() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::{BrushTip, BrushWetMix, ColorMixSpace};

    let extent = [640u32, 576u32];
    let (cx, cy, rad) = (288.0_f32, 288.0_f32, 256.0_f32);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut brush = wet_test_brush(
        BrushWetMix { charge: 0.0, dilution: 1.0, pull: 1.0, mix_space: ColorMixSpace::Classic, mix_as_one: true, ..Default::default() },
        BrushAccumulation::Flow,
    );
    brush.tip = BrushTip::AnalyticEllipse;
    (brush.diameter, brush.spacing, brush.flow, brush.opacity, brush.hardness) = (512.0, 0.1, 1.0, 1.0, 1.0);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let dabs = [
        Dab {
            dilution: 1.0,
            contact: [1.0, 0.0, 0.0, 1.0],
            material: [0.0, 1.0, 0.0, 0.0],
            ..make_dab([cx, cy], rad, [1.0; 4], 1.0, 1.0)
        },
        Dab {
            dilution: 1.0,
            contact: [1.0, 0.0, 1.0, 1.0],
            material: [0.0, 1.0, 0.0, 0.0],
            ..make_dab([608.0, cy], 12.0, [1.0; 4], 1.0, 1.0)
        },
    ];

    for &(ox, oy, clear_bg) in &[(0u32, 0u32, false), (5, 7, false), (11, 13, true)] {
        let dot_px = |x: u32, y: u32| -> [u8; 4] {
            if x >= 576 { [0, 0, 0, 0] }
            else if (x + ox) % 16 < 6 && (y + oy) % 16 < 6 { [220, 32, 48, 255] }
            else if clear_bg { [0, 0, 0, 0] }
            else { [255, 255, 255, 255] }
        };
        let (mut sum, mut count) = ([0.0_f64; 4], 0.0_f64);
        for y in 0..576u32 {
            let dy = (y as f32 + 0.5) - cy;
            for x in 0..576u32 {
                let dx = (x as f32 + 0.5) - cx;
                if dx * dx + dy * dy < rad * rad {
                    let p = dot_px(x, y);
                    let a = f64::from(p[3]) / 255.0;
                    for c in 0..3 { sum[c] += (f64::from(p[c]) / 255.0) * a; }
                    sum[3] += a;
                    count += 1.0;
                }
            }
        }
        let expected = [sum[0] / count * 255.0, sum[1] / count * 255.0, sum[2] / count * 255.0, sum[3] / count * 255.0];
        let mut doc = paint_document(extent, "mix-one-dot-screen");
        paint_mut(&mut doc).base = Some(PaintBase::new(rgba8_source(extent, dot_px).into()));
        let tid = target(&doc);
        submit_settled(&mut r, FramePacket {
            reset_layers: true,
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        });
        let px = canonical_pixels(&mut r);
        let got = premul_srgb_u8(pixel_at(&px, extent[0], 608, 288));
        let err = (0..4).map(|c| (f64::from(got[c]) - expected[c]).abs()).fold(0.0_f64, f64::max);
        assert!(
            err <= 3.0,
            "dot screen phase=({ox},{oy}) clear={clear_bg}: got={got:?} expected={expected:.1?} err={err:.2}/255"
        );
    }
}

#[test]
fn wet_swatch_splits_oversized_group_without_repeating_pickup() {
    use layer_core::{BrushWetMix, ColorMixSpace, StrokeTool, default_brush};
    const GROUND: [f32; 4] = [0.02, 0.12, 0.85, 1.0];
    let (extent, dst) = ([1280u32, 1280u32], [320u32, 320u32]);
    let mut doc = paint_document(extent, "wet-oversized-swatch");
    paint_mut(&mut doc).base = Some(two_tone_ground_base(extent, GROUND));
    let tid = target(&doc);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 1152.0;
    brush.opacity = 1.0;
    brush.hardness = 1.0;
    brush.spacing = 0.2;
    brush.grain = None;
    brush.rendering.accumulation = BrushAccumulation::Flow;
    brush.color_rgba_linear = [1.0, 1.0, 0.0, 1.0];
    brush.wet_mix = BrushWetMix { dilution: 0.5, charge: 0.5, attack: 1.0, pull: 0.6, blur: 0.3, mix_space: ColorMixSpace::Paint, ..Default::default() };
    let mut dab = make_dab([640.0, 640.0], 576.0, [1.0, 1.0, 0.0, 1.0], 1.0, 1.0);
    dab.dilution = brush.wet_mix.dilution;
    dab.material = [0.0, brush.wet_mix.pull, brush.wet_mix.charge, 0.0];
    dab.contact = [1.0, 0.0, 0.0, 1.0];
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);

    let mut r_canvas = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_settled(&mut r_canvas, FramePacket {
        reset_layers: true,
        dabs: &[dab],
        dab_batches: &[make_batch(tid, 950, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let reference = reduce_linear_area(&canonical_pixels(&mut r_canvas), [extent[0] as usize, extent[1] as usize], [dst[0] as usize, dst[1] as usize], true);

    let mut r_strip = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let req = BrushStampRequest { style, dabs: vec![dab], bounds: Rect::from_extent(extent), shape_strength: None, size: dst, colored_ground: Some(GROUND), pad: true };
    let warm = stamp_preview_readback(&mut r_strip, req.clone(), 951);
    let Some(StampPreview::Swatch(sw)) = r_strip.request_stamp_preview(952, &req).unwrap() else { panic!("must chunk") };
    assert!(!sw.chunks.is_empty());
    for work in &sw.chunks {
        let SwatchWork::Wet(batch, cost) = work else { continue };
        assert!(batch.pickups.is_empty() && batch.initialized && *cost <= SWATCH_INITIAL_WORK);
    }
    drop(sw);

    crate::test_support::take_brush_stamp_pairs();
    let strip = stamp_preview_readback(&mut r_strip, req.clone(), 953);
    assert_eq!(strip.bytes, warm.bytes);
    let pairs = crate::test_support::take_brush_stamp_pairs();
    assert!(pairs.len() >= 2 && pairs[0] <= SWATCH_INITIAL_WORK, "{pairs:?}");
    r_strip.set_brush_stamp_moving(true);
    let moving_strip = stamp_preview_readback(&mut r_strip, req.clone(), 958);
    assert_eq!(moving_strip.bytes, warm.bytes);
    r_strip.set_brush_stamp_moving(false);
    assert!(r_strip.stamp.swatch_cache.is_some());
    assert!(r_strip.request_brush_stamp(954, &req).unwrap());
    r_strip.cancel_brush_stamp();
    assert!(r_strip.stamp.swatch_cache.is_some());
    let after_cancel = stamp_preview_readback(&mut r_strip, req.clone(), 955);
    assert_eq!(after_cancel.bytes, warm.bytes);
    submit_settled(&mut r_strip, FramePacket {
        reset_layers: true,
        dabs: &[dab],
        dab_batches: &[make_batch(tid, 956, DabBatchKind::Persistent, true, true, 0, 1, req.style.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    assert!(r_strip.stamp.swatch_cache.is_none());
    assert_eq!(stamp_preview_readback(&mut r_strip, req, 957).bytes, warm.bytes);
    let ground_u8 = Some(premul_srgb_u8(GROUND));
    for (region, range) in [("left", 0..dst[0] as usize / 2), ("right", dst[0] as usize / 2..dst[0] as usize)] {
        let (mae, p99, union) = region_pad_errors(&strip.bytes, &reference, [dst[0] as usize, dst[1] as usize], 4, ground_u8, range);
        assert!(mae <= 1.0 && p99 <= 3.0 && union > 0, "{region}: mae={mae:.3} p99={p99:.1} union={union}");
    }
}

#[test]
fn swatch_pace_sizes_slices_by_measured_gpu_time() {
    let mut pace = SwatchPace::default();
    assert_eq!(pace.budget(true), SWATCH_INITIAL_WORK);
    assert_eq!(pace.budget(false), SWATCH_INITIAL_WORK);

    pace.observe(SWATCH_INITIAL_WORK, 5_000_000);
    let moving_budget = pace.budget(true);
    let first_rest = pace.budget(false);
    assert_eq!(moving_budget, SWATCH_INITIAL_WORK);
    assert_eq!(first_rest, SWATCH_INITIAL_WORK * 4);

    pace.observe(first_rest, 20_000_000);
    let steady_rest = pace.budget(false);
    assert!((steady_rest as i64 - 1_310_720).abs() <= 8, "{steady_rest}");
    assert!((pace.budget(true) as i64 - SWATCH_INITIAL_WORK as i64).abs() <= 8, "resumed drag drops back to 5 ms immediately");

    pace.observe(SWATCH_INITIAL_WORK, 0);
    assert_eq!(pace.budget(true), SWATCH_INITIAL_WORK, "single zero-ns outlier cannot raise budget alone");
    pace.observe(SWATCH_INITIAL_WORK, 100_000);
    assert_eq!(pace.budget(true), SWATCH_INITIAL_WORK * 4, "two fast samples raise budget up to 4x cap");

    let mut held = SwatchPace::default();
    held.observe(SWATCH_INITIAL_WORK, 2_500_000);
    held.observe(SWATCH_INITIAL_WORK, 2_500_000);
    let base = held.budget(true);
    assert_eq!(base, SWATCH_INITIAL_WORK * 2);
    for _ in 0..3 {
        held.observe(base, 25_000_000);
        assert_eq!(held.budget(true), base, "three held-up samples leave second-fastest unchanged");
    }
    held.observe(base, 25_000_000);
    assert!((held.budget(true) as i64 - (base as i64 * 5 / 25)).abs() <= 4, "four slower samples drop second-fastest: {}", held.budget(true));

    let mut slow = SwatchPace::default();
    slow.observe(SWATCH_INITIAL_WORK, 60_000_000);
    assert_eq!(slow.budget(true), SWATCH_MIN_WORK);
    assert!((slow.budget(false) as i64 - 109_227).abs() <= 4);

    let mut fast = SwatchPace::default();
    fast.observe(SWATCH_INITIAL_WORK, 100_000);
    assert_eq!(fast.budget(false), SWATCH_INITIAL_WORK * 4);
    fast.observe(SWATCH_INITIAL_WORK * 4, 400_000);
    assert_eq!(fast.budget(false), SWATCH_INITIAL_WORK * 16);

    let t0 = web_time::Instant::now();
    let submitted = t0 + std::time::Duration::from_millis(5);
    let ms = |m| t0 + std::time::Duration::from_millis(m);
    assert_eq!(SwatchStep::measured_gpu_ns(submitted, Some((ms(4), Some(1))), Some((ms(12), Some(1)))), Some(7_000_000));
    assert_eq!(SwatchStep::measured_gpu_ns(submitted, Some((ms(15), Some(1))), Some((ms(21), Some(2)))), Some(6_000_000));
    assert_eq!(SwatchStep::measured_gpu_ns(submitted, Some((ms(15), Some(1))), Some((ms(15), Some(1)))), None);
    assert_eq!(SwatchStep::measured_gpu_ns(submitted, Some((ms(15), None)), Some((ms(21), None))), Some(6_000_000));
}

#[test]
fn swatch_step_excludes_direct_queue_work_and_measures_idle_slice() {
    let mut r = crate::WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let shader = r.device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            "@group(0) @binding(0) var<storage, read_write> out: array<u32>;
             @compute @workgroup_size(64) fn main(@builtin(global_invocation_id) id: vec3<u32>) {
                 var v = id.x;
                 for (var i = 0u; i < 200000u; i++) { v = v * 1664525u + 1013904223u; }
                 out[id.x & 63u] = v;
             }".into(),
        ),
    });
    let pl = r.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None, layout: None, module: &shader, entry_point: Some("main"),
        compilation_options: Default::default(), cache: None,
    });
    let buf = r.device.create_buffer(&wgpu::BufferDescriptor {
        label: None, size: 256, usage: wgpu::BufferUsages::STORAGE, mapped_at_creation: false,
    });
    let bg = r.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None, layout: &pl.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: buf.as_entire_binding() }],
    });
    let mut enc = r.device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pl);
        pass.set_bind_group(0, &bg, &[]);
        pass.dispatch_workgroups(16384, 1, 1);
    }
    let heavy = enc.finish();
    let mut style = DabStyle::for_brush(&layer_core::BrushSnapshot::default(), layer_core::StrokeTool::Brush);
    style.wet_mix = layer_core::BrushWetMix { amount_of_paint: 0.7, density: 0.6, pull: 0.5, charge: 0.8, ..Default::default() };
    let dabs = (0..120).map(|i| Dab {
        center: layer_core::Point { x: 20.0 + i as f32 * 4.0, y: 40.0 },
        radii: [18.0, 18.0], rotation: [1.0, 0.0], dilution: 0.0, motion: [4.0, 0.0],
        color_rgba_linear: [0.8, 0.2, 0.2, 1.0], flow: 0.8, hardness: 0.5,
        texture_sign: [1.0; 2], material: [0.0; 4], previous: [0.0; 4],
        contact: [1.0, 0.0, 0.0, 0.0], previous_contact: [0.0, 0.0, 0.0, 1.0],
    }).collect();
    let req = layer_render::BrushStampRequest {
        style, dabs, bounds: layer_core::Rect { min: layer_core::Point { x: 0.0, y: 0.0 }, max: layer_core::Point { x: 520.0, y: 80.0 } },
        shape_strength: None, size: [400, 80], colored_ground: None, pad: true,
    };
    while !r.request_brush_stamp(1, &req).unwrap() { std::thread::yield_now(); }
    while r.take_brush_stamp().is_none() { std::thread::yield_now(); }
    r.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let StampPreview::Swatch(sw) = r.request_swatch_preview(2, &req).unwrap().unwrap() else { panic!("expected swatch"); };
    let idle_step = sw.step.as_ref().expect("idle slice submitted");
    while !idle_step.submission.complete() { std::thread::yield_now(); }
    let idle_ns = idle_step.gpu_ns().expect("idle slice must not collapse into same-poll None");
    assert!(idle_ns > 0, "idle slice must report non-zero gpu_ns");
    r.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    r.queue.submit([heavy]);
    let StampPreview::Swatch(sw) = r.step_swatch_preview(sw) else { panic!("expected swatch"); };
    let step = sw.step.as_ref().expect("second slice submitted");
    while !step.submission.complete() { std::thread::yield_now(); }
    let (ahead_t, _) = *step.ahead.get().expect("ahead observed direct queue submission");
    let (done_t, _) = *step.done.get().expect("done observed slice");
    assert!(ahead_t > step.submitted, "ahead must wait for raw queue.submit ahead of the slice");
    if let Some(gpu_ns) = step.gpu_ns() {
        let wall_ns = done_t.saturating_duration_since(step.submitted).as_nanos() as u64;
        assert!(gpu_ns < wall_ns, "gpu_ns={gpu_ns} must exclude direct queue wait (wall_ns={wall_ns})");
    }
    r.stamp.recycle_swatch(sw);
}

#[test]
fn copy_pickups_shares_buckets_by_midpoint_and_keeps_canvas_one_to_one() {
    let run = |count, max_pickups| {
        let mut p = CopyPickups::new(count, max_pickups, 0.072, 3);
        (0..count).map(|_| p.next_plot()).collect::<Vec<_>>()
    };
    assert_eq!(run(3, usize::MAX), vec![(0, Some(0)), (1, Some(1)), (2, Some(2))]);
    assert_eq!(run(3, 1), vec![(0, None), (0, Some(0)), (0, None)]);
    assert_eq!(run(6, 1), vec![(0, None), (0, None), (0, Some(0)), (0, None), (0, None), (0, None)]);
    assert_eq!(run(6, 3), vec![(0, Some(0)), (0, None), (1, Some(1)), (1, None), (2, Some(2)), (2, None)]);
    assert_eq!(run(4, 3), vec![(0, Some(0)), (0, None), (1, Some(1)), (2, Some(2))]);
}

#[test]
fn stamp_finish_waits_for_held_transfer_switches_once_and_reads_cold_and_warm_tiles() {
    let extent = [4352, 256];
    let mut doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let row = |y: f32, color: [f32; 4]| -> Vec<Dab> {
        (0..17).map(|c| make_dab([c as f32 * 256.0 + 128.0, y], 40.0, color, 1.0, 1.0)).collect()
    };
    let bg = row(128.0, [0.1, 0.75, 0.2, 1.0]);
    let s1_rev = layer_core::raster::RasterRevision::pending();
    submit_settled(&mut r, FramePacket {
        reset_layers: true, dabs: &bg,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 17, style.clone(), extent)],
        stamp_publication: Some((tid, &s1_rev)),
        ..packet(doc.scene(), extent)
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while !s1_rev.host_backed() {
        assert!(Instant::now() < deadline, "stroke 1 did not back");
        std::thread::sleep(Duration::from_millis(1));
    }
    paint_mut(&mut doc).raster = s1_rev.clone();
    let before_s2 = canonical_pixels(&mut r);

    let s2 = row(128.0, [0.9, 0.15, 0.1, 1.0]);
    submit_ready(&mut r, FramePacket {
        dabs: &s2,
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 17, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    let live_s2 = canonical_pixels(&mut r);

    r.paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.clear();
    {
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        r.evict_raster(u64::MAX, &[], &[], &mut enc);
    }
    let used = r.raster_tiers.raster.used();
    let saved_limit = r.raster_tiers.raster.limit();
    let finish_base = r.stamp_finish_need(tid, None) - r.stamp_source_reserve_bytes(tid, None);
    r.raster_tiers.raster.set_limit(used + 2 * (25 * 1024 * 1024 - finish_base), 0);
    let hold_first = r.prioritize_raster_presentation();
    let pub_rev = layer_core::raster::RasterRevision::pending();
    let view = packet(doc.scene(), extent).view;
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
        stamp_publication: Some((tid, &pub_rev)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    while r.stamp.merging.as_ref().is_some_and(|m| m.next_page < 16) {
        assert!(Instant::now() < deadline, "first 16 cold tiles did not encode");
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    {
        let m = r.stamp.merging.as_ref().expect("17-tile stroke must still be merging");
        assert_eq!(m.max_destinations, 16);
        assert_eq!(m.next_page, 16);
    }
    assert!(pub_rev.try_data().is_none(), "tile 17 must wait before switching");
    assert!(r.stamp_merge_wait().is_some(), "tile 17 must report a worker wait");
    r.poll_pending(view).unwrap();
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, 16);
    assert!(pub_rev.try_data().is_none());

    drop(hold_first);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !r.stamp.merging.as_ref().unwrap().destinations.iter().all(StagedDestination::reusable) || !r.stamp_merge_ready() {
        assert!(Instant::now() < deadline, "first transfer did not back");
        complete(&r);
        std::thread::sleep(Duration::from_millis(1));
    }
    let hold_last = r.prioritize_raster_presentation();
    let deadline = Instant::now() + Duration::from_secs(30);
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline, "switch did not finish");
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    assert!(pub_rev.try_data().is_some(), "final submission must switch once");
    assert!(!pub_rev.host_backed(), "last transfer must remain held");
    let pages = &r.paint_layers.iter().find(|l| l.id == tid).unwrap().pages;
    assert!(!pages.iter().any(|p| p.coordinate == [0, 0]), "tile 0 must be cold after reuse");
    assert!(pages.iter().any(|p| p.coordinate == [16, 0]), "tile 16 must stay warm while unbacked");
    assert_eq!(pages.len(), 16);
    assert!(crate::test_support::max_error(&canonical_pixels(&mut r), &live_s2) < 1e-3, "cold tile 0 and warm tiles 1..16 must read right");

    paint_mut(&mut doc).raster = pub_rev.clone();
    let s3 = [
        make_dab([128.0, 128.0], 24.0, [0.1, 0.2, 0.95, 1.0], 0.6, 1.0),
        make_dab([16.0 * 256.0 + 128.0, 128.0], 24.0, [0.1, 0.2, 0.95, 1.0], 0.6, 1.0),
    ];
    let s3_pub = layer_core::raster::RasterRevision::pending();
    submit_ready(&mut r, FramePacket {
        dabs: &s3,
        dab_batches: &[make_batch(tid, 3, DabBatchKind::Persistent, true, true, 0, 2, style, extent)],
        stamp_publication: Some((tid, &s3_pub)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    let after_s3 = canonical_pixels(&mut r);
    let (p0, p16) = (pixel_at(&after_s3, extent[0], 128, 128), pixel_at(&after_s3, extent[0], 16 * 256 + 128, 128));
    assert!((p0[0] - p16[0]).abs() < 2e-2 && (p0[2] - p16[2]).abs() < 2e-2 && p0[2] > 0.4, "paint over cold tile 0 and warm unbacked tile 16 must match: {p0:?} vs {p16:?}");

    drop(hold_last);
    while !pub_rev.host_backed() || !s3_pub.host_backed() {
        assert!(Instant::now() < deadline, "last transfer did not back after release");
        std::thread::sleep(Duration::from_millis(1));
    }
    r.raster_tiers.raster.set_limit(saved_limit, 0);
    paint_mut(&mut doc).raster = s1_rev.clone();
    submit_settled(&mut r, FramePacket {
        restore_rasters: &[(tid, s1_rev)],
        ..packet(doc.scene(), extent)
    });
    assert_eq!(canonical_pixels(&mut r), before_s2, "undo after backing must restore predecessor exactly");
}

#[test]
fn gouache_600px_over_several_windows_stays_under_live_paint_plus_one_window() {
    let extent = [4096, 1024];
    let doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut brush = default_brush(DefaultBrushPreset::OpaqueGouache);
    brush.diameter = 600.0;
    brush.grain = None;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let dabs: Vec<Dab> = (0..30).map(|i| {
        let mut d = make_dab([320.0 + i as f32 * 120.0, 512.0], 300.0, [0.85, 0.25, 0.12, 1.0], 0.85, 0.9);
        d.dilution = style.wet_mix.dilution;
        d.material = [0.0, 0.8, 1.0, 0.0];
        d
    }).collect();

    let mut ref_r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    submit_ready(&mut ref_r, FramePacket {
        reset_layers: true, dabs: &dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&ref_r);
    let touched = ref_r.stamp.committed_pages(tid, StrokeId(1)).unwrap().len();
    assert!(touched >= 32, "600 px stroke should cover multiple windows, got {touched}");
    let live_used = ref_r.raster_tiers.raster.used() - ref_r.stamp_finish_need(tid, None);
    submit_settled(&mut ref_r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let expected = canonical_pixels(&mut ref_r);

    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let window = 25 * 1024 * 1024;
    let ceiling = live_used + window;
    r.raster_tiers.raster.set_limit(ceiling, 0);
    submit_ready(&mut r, FramePacket {
        reset_layers: true, dabs: &dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    assert!(r.take_refused_stroke().is_none(), "painting must reach its last stamp without refusal");
    assert_eq!(r.stamp.committed_pages(tid, StrokeId(1)).unwrap().len(), touched);
    let mut peak = r.raster_tiers.raster.used();

    let pub_rev = layer_core::raster::RasterRevision::pending();
    let view = packet(doc.scene(), extent).view;
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
        stamp_publication: Some((tid, &pub_rev)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    assert!(r.stamp.merging.as_ref().is_some_and(|m| m.max_destinations < touched), "finish must span multiple windows");
    peak = peak.max(r.raster_tiers.raster.used());
    let deadline = Instant::now() + Duration::from_secs(60);
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline, "600 px gouache finish did not settle");
        complete(&r);
        r.poll_pending(view).unwrap();
        peak = peak.max(r.raster_tiers.raster.used());
    }
    complete(&r);
    r.stamp.reclaim_completed();
    peak = peak.max(r.raster_tiers.raster.used());
    while !pub_rev.host_backed() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(r.take_refused_stroke().is_none(), "must finish without refusal");
    assert!(peak <= ceiling, "peak {peak} exceeded live paint ({live_used}) + one window ({window}) = {ceiling}");
    assert!(crate::test_support::max_error(&canonical_pixels(&mut r), &expected) < 1e-3);
}

#[test]
fn urgent_stamp_settlement_obeys_window_ceiling() {
    let extent = [4096, 512];
    let doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs: Vec<Dab> = (0..32).map(|i| {
        make_dab([(i % 16) as f32 * 256.0 + 128.0, (i / 16) as f32 * 256.0 + 128.0], 40.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0)
    }).collect();

    let mut ref_r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    submit_settled(&mut ref_r, FramePacket {
        reset_layers: true, dabs: &dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    let expected = canonical_pixels(&mut ref_r);

    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    submit_ready(&mut r, FramePacket {
        reset_layers: true, dabs: &dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, 32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    let live_used = r.raster_tiers.raster.used() - r.stamp_finish_need(tid, None);
    let ceiling = live_used + 21 * 1024 * 1024;
    r.raster_tiers.raster.set_limit(ceiling, 0);
    let pub_rev = layer_core::raster::RasterRevision::pending();
    let view = packet(doc.scene(), extent).view;
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
        stamp_publication: Some((tid, &pub_rev)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    assert!(r.stamp.merging.as_ref().unwrap().max_destinations <= 16);
    let mut peak = r.raster_tiers.raster.used();
    let deadline = Instant::now() + Duration::from_secs(30);
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline);
        complete(&r);
        r.expedite_pending_merge();
        r.poll_pending(view).unwrap();
        peak = peak.max(r.raster_tiers.raster.used());
    }
    assert!(r.take_refused_stroke().is_none());
    assert!(peak <= ceiling, "urgent settlement peak {peak} exceeded ceiling {ceiling}");
    assert!(crate::test_support::max_error(&canonical_pixels(&mut r), &expected) < 1e-3);
}

#[test]
fn offset_photo_empty_layer_mask_and_back_to_back_stroke_match_reference() {
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use crate::test_support::max_error;
    let extent = [1536, 512];
    let style = stamp_style(BrushAccumulation::Flow, 0.7, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs: Vec<Dab> = (0..12).map(|i| {
        make_dab([(i % 6) as f32 * 256.0 + 128.0, (i / 6) as f32 * 256.0 + 128.0], 50.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0)
    }).collect();
    let run_bounded = |doc: &Document, strokes: &[(&[Dab], DabBatch)], tight: bool| -> Vec<[f32; 4]> {
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
        if tight {
            let used = r.raster_tiers.raster.used();
            r.raster_tiers.raster.set_limit(used + 8 * 1024 * 1024, 0);
        }
        for (stroke_dabs, batch) in strokes {
            submit_settled(&mut r, FramePacket { dabs: stroke_dabs, dab_batches: std::slice::from_ref(batch), ..packet(doc.scene(), extent) });
        }
        canonical_pixels(&mut r)
    };

    let mut photo_doc = paint_document(extent, "offset-photo");
    let photo = rgba8_source([1600, 600], |x, y| [(x % 251) as u8, (y % 241) as u8, ((x + y) % 239) as u8, 255]);
    paint_mut(&mut photo_doc).base = Some(PaintBase { offset: [37, 53], ..PaintBase::new(photo.into()) });
    let ptid = target(&photo_doc);
    let pb = [(dabs.as_slice(), make_batch(ptid, 1, DabBatchKind::Persistent, true, true, 0, 12, style.clone(), extent))];
    assert!(max_error(&run_bounded(&photo_doc, &pb, true), &run_bounded(&photo_doc, &pb, false)) < 1e-3, "offset photo");

    let empty_doc = doc_with_color(extent, DocumentColor::default());
    let etid = target(&empty_doc);
    let eb = [(dabs.as_slice(), make_batch(etid, 1, DabBatchKind::Persistent, true, true, 0, 12, style.clone(), extent))];
    assert!(max_error(&run_bounded(&empty_doc, &eb, true), &run_bounded(&empty_doc, &eb, false)) < 1e-3, "empty layer");

    let mut mdoc = paint_document(extent, "mask");
    paint_mut(&mut mdoc).base = Some(PaintBase::new(rgba8_source(extent, |_, _| [40, 180, 220, 255]).into()));
    let mut mask = reveal_all(extent, [0; 2]);
    mask.source.default_coverage = 0.0;
    set_mask(&mut mdoc, mask);
    let mtid = SourceTarget::Coverage(mask_snapshot(&mdoc).target);
    let mb = [(dabs.as_slice(), make_batch(mtid, 1, DabBatchKind::Persistent, true, true, 0, 12, style.clone(), extent))];
    assert!(max_error(&run_bounded(&mdoc, &mb, true), &run_bounded(&mdoc, &mb, false)) < 1e-3, "mask");

    let dabs2: Vec<Dab> = (0..12).map(|i| {
        make_dab([(i % 6) as f32 * 256.0 + 148.0, (i / 6) as f32 * 256.0 + 128.0], 45.0, [0.1, 0.25, 0.9, 1.0], 1.0, 1.0)
    }).collect();
    let two_strokes = [
        (dabs.as_slice(), make_batch(etid, 1, DabBatchKind::Persistent, true, true, 0, 12, style.clone(), extent)),
        (dabs2.as_slice(), make_batch(etid, 2, DabBatchKind::Persistent, true, true, 0, 12, style, extent)),
    ];
    assert!(max_error(&run_bounded(&empty_doc, &two_strokes, true), &run_bounded(&empty_doc, &two_strokes, false)) < 1e-3, "back to back strokes");
}

#[test]
fn fitting_512px_stamp_stroke_makes_no_extra_submits_copies_or_dispatches() {
    use layer_core::authored::{Occurrence, OccurrenceContent, PaintBase, PaintSource, RecordChange};
    use layer_core::color::{ColorProfile, source::{SourceChannels, SourceImage, SourceInterpretation, rgba8_source}};
    use layer_core::PortableId;

    let make_stroke = |cols: u32, rows: u32, diameter: f32| -> (DabStyle, Vec<Dab>) {
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = diameter;
        brush.grain = None;
        let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        let dabs = (0..rows).flat_map(|y| (0..cols).map(move |x| {
            make_dab([x as f32 * 256.0 + 128.0, y as f32 * 256.0 + 128.0], 64.0, [0.85, 0.2, 0.15, 1.0], 0.9, 0.9)
        })).collect();
        (style, dabs)
    };

    for (cols, rows, diameter, cold, max_subs, max_resolve_passes, max_total_passes) in [
        (4u32, 4u32, 512.0f32, false, 1u64, 1u64, 6u64),
        (4, 4, 512.0, true, 2, 1, 20),
        (9, 4, 512.0, false, 3, 2, 10),
        (9, 4, 512.0, true, 6, 2, 46),
        (9, 9, 2048.0, false, 5, 3, 18),
        (9, 9, 2048.0, true, 11, 3, 98),
    ] {
        let pages = (cols * rows) as usize;
        let extent = [cols * 256, rows * 256];
        let (style, dabs) = make_stroke(cols, rows, diameter);
        let mut doc = paint_document(extent, if cold { "cold-photo" } else { "warm-photo" });
        paint_mut(&mut doc).base = Some(PaintBase::new(
            rgba8_source(extent, |x, y| [(x % 251) as u8, (y % 241) as u8, 128, 255]).into(),
        ));
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
        submit_ready(&mut r, FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        complete(&r);
        let touched = r.stamp.committed_pages(tid, StrokeId(1)).unwrap().len();
        assert_eq!(touched, pages, "case ({cols}x{rows}, cold={cold}) touched {touched} pages");
        if cold {
            r.source_tiles = std::cell::RefCell::new(crate::scene::sources::DecodedTiles::within(&r.scene_tiers.display, doc.composition().color.space));
            r.memory.invalidate_limits();
            r.refresh_memory_limits();
        }

        let before = crate::test_support::PassCounts::snapshot();
        let restores_before = r.metrics.native_restore_submissions;
        let _ = crate::test_support::take_stamp_merges();
        let pub_rev = layer_core::raster::RasterRevision::pending();
        let pen_up = FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            stamp_publication: Some((tid, &pub_rev)),
            ..packet(doc.scene(), extent)
        };
        let view = packet(doc.scene(), extent).view;
        submit_ready(&mut r, pen_up).unwrap();
        if cold && pages == 16 {
            let ready_or_recorded = r.stamp.merging.as_ref().and_then(|m| m.piece_inputs.as_ref())
                .map_or(0, |(_, _, a)| a.pending().filter(|p| p.ready() || p.recorded()).count());
            let in_flight = r.moving_decode.as_ref().map_or(0, |(_, q)| q.awaited()) + r.source_results.len();
            assert!(ready_or_recorded + in_flight >= 16, "cold 16-page finish must queue independent reads in parallel, got ready={ready_or_recorded}, in_flight={in_flight}");
        }
        let deadline = Instant::now() + Duration::from_secs(60);
        while r.stamp.merge_pending() || r.has_pending_submission() {
            assert!(Instant::now() < deadline, "({pages}, cold={cold}) timed out: {:?}", r.outstanding_terms());
            r.wait_idle().unwrap();
            r.poll_pending(view).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        r.wait_idle().unwrap();
        let delta = crate::test_support::PassCounts::snapshot().delta(before);
        let merges = crate::test_support::take_stamp_merges();
        assert!(!r.stamp.merge_pending() && !r.has_pending_submission(), "({pages}, cold={cold}): must be settled");
        assert!(pub_rev.try_data().is_some(), "({pages}, cold={cold}): published");
        assert_eq!(r.metrics.native_restore_submissions - restores_before, 0, "({pages}, cold={cold}): zero restore copies");
        assert_eq!(delta.texture_copies, 0, "({pages}, cold={cold}): zero texture copies");
        assert_eq!(merges.len(), pages, "({pages}, cold={cold}): one resolve dispatch per page");
        assert!(delta.submissions <= max_subs, "({pages}, cold={cold}): submissions {} > {max_subs}", delta.submissions);
        assert!(delta.stamp_resolve_passes <= max_resolve_passes, "({pages}, cold={cold}): resolve passes {} > {max_resolve_passes}", delta.stamp_resolve_passes);
        assert!(delta.total <= max_total_passes, "({pages}, cold={cold}): total passes {} > {max_total_passes}", delta.total);
        if pages <= 36 {
            let mut ref_r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
            submit_settled(&mut ref_r, FramePacket {
                reset_layers: true, dabs: &dabs,
                dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent)],
                ..packet(doc.scene(), extent)
            });
            assert!(crate::test_support::max_error(&canonical_pixels(&mut r), &canonical_pixels(&mut ref_r)) < 1e-3, "({pages}, cold={cold}): pixel mismatch");
        }
    }

    let u16_extent = [256, 256];
    let u16_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U16 };
    let mut u16_doc = doc_with_color(u16_extent, u16_color);
    let paint_tid = target(&u16_doc);
    let interp = SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U16, profile: ColorProfile::Builtin(RgbSpace::Srgb), profile_assumed: false };
    let mut tiles = std::collections::BTreeMap::new();
    tiles.insert([0, 0], Arc::new(layer_core::raster::TileBlob::encode(interp.descriptor(), &vec![0u8; 256 * 256 * 8]).unwrap()));
    let photo16 = layer_core::Image::new(Arc::new(SourceImage { extent: u16_extent, resolution: None, interpretation: interp, tiles }));
    let paint2 = u16_doc.artwork.paint.insert(PortableId::random(), PaintSource {
        domain: u16_extent, raster: Default::default(), base: Some(PaintBase::new(photo16)), operations: Arc::default(),
    }).unwrap();
    let mut occ = Occurrence::new(OccurrenceContent::Paint(paint2), "hidden-u16-photo");
    occ.visible = false;
    let occ2 = u16_doc.artwork.occurrences.insert(PortableId::random(), occ).unwrap();
    let stack = u16_doc.composition().result;
    u16_doc.artwork.stacks.get_mut(stack).unwrap().entries.insert(0, occ2);
    u16_doc.apply(layer_core::Edit::Stack(RecordChange { handle: stack, id: u16_doc.artwork.stacks.id(stack).unwrap(), value: u16_doc.artwork.stacks.get(stack).cloned() })).unwrap();
    let mut r16 = WgpuRasterizer::new_native_headless(u16_color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dab = [make_dab([128.0, 128.0], 32.0, [0.9, 0.2, 0.1, 1.0], 1.0, 1.0)];
    submit_settled(&mut r16, FramePacket { reset_layers: true, ..packet(u16_doc.scene(), u16_extent) });
    assert!(!r16.scene_pipelines.source.integer.ready(), "hidden U16 photo must not compile source.integer during load");
    let pub16 = layer_core::raster::RasterRevision::pending();
    submit_settled(&mut r16, FramePacket {
        dabs: &dab,
        dab_batches: &[make_batch(paint_tid, 1, DabBatchKind::Persistent, true, true, 0, 1, style, u16_extent)],
        stamp_publication: Some((paint_tid, &pub16)),
        ..packet(u16_doc.scene(), u16_extent)
    });
    assert!(pub16.try_data().is_some());
    assert!(!r16.scene_pipelines.source.integer.ready(), "unrelated hidden U16 photo must not trigger source.integer compilation on an empty layer stamp finish");
}

#[test]
fn stamp_finish_waits_for_full_capture_worker_queue() {
    let extent = [512, 256];
    let mut doc = doc_with_color(extent, DocumentColor::default());
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let view = packet(doc.scene(), extent).view;
    submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });

    let fill_queue = |r: &mut WgpuRasterizer, doc: &mut layer_core::Document, first_id: u64| {
        let mut revs = Vec::new();
        for i in 0..15u64 {
            let rev = layer_core::raster::RasterRevision::pending();
            let d = [make_dab([128.0, 128.0], 24.0, [0.2 + 0.03 * i as f32, 0.4, 0.8, 1.0], 0.8, 1.0)];
            submit_ready(r, FramePacket {
                dabs: &d,
                dab_batches: &[make_batch(tid, first_id + i, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
                stamp_publication: Some((tid, &rev)),
                ..packet(doc.scene(), extent)
            }).unwrap();
            paint_mut(doc).raster = rev.clone();
            revs.push(rev);
        }
        assert!(r.raster_ready(), "15 held stamp captures must leave pen-down open");
        assert!(!r.raster_can_accept(1), "15 held captures must fill the stamp worker queue");
        revs
    };

    let submit_unblocked = |r: &mut WgpuRasterizer, frame: FramePacket<'_>| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            r.poll_pending(frame.view).unwrap();
            match r.submit_when_ready(frame, None) {
                std::task::Poll::Ready(res) => { res.unwrap(); break; }
                std::task::Poll::Pending => {
                    assert!(Instant::now() < deadline, "submit_unblocked timed out: {:?}", r.outstanding_terms());
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    };

    let hold_flush = r.prioritize_raster_presentation();
    let held1 = fill_queue(&mut r, &mut doc, 1);
    let two_tiles = [
        make_dab([128.0, 128.0], 30.0, [0.9, 0.15, 0.1, 1.0], 1.0, 1.0),
        make_dab([384.0, 128.0], 30.0, [0.1, 0.85, 0.2, 1.0], 1.0, 1.0),
    ];
    submit_unblocked(&mut r, FramePacket {
        dabs: &two_tiles,
        dab_batches: &[make_batch(tid, 17, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    });
    complete(&r);
    let live_two = canonical_pixels(&mut r);

    {
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        r.evict_raster(u64::MAX, &[], &[], &mut enc);
    }
    let saved_limit = r.raster_tiers.raster.limit();
    r.raster_tiers.raster.set_limit(r.raster_tiers.raster.used(), 0);
    let pub17 = layer_core::raster::RasterRevision::pending();
    submit_unblocked(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 17, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
        stamp_publication: Some((tid, &pub17)),
        ..packet(doc.scene(), extent)
    });
    complete(&r);
    assert!(r.stamp.merge_pending(), "window flush must wait while worker queue is full");
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, 1);
    assert!(pub17.try_data().is_none());
    assert!(r.stamp_merge_wait().is_some());
    r.poll_pending(view).unwrap();
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, 1);

    drop(hold_flush);
    let deadline = Instant::now() + Duration::from_secs(30);
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline, "two-tile merge did not finish after worker drained");
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    assert!(matches!(pub17.try_data(), Some(Ok(_))), "two-tile publication failed: {:?}", pub17.try_data());
    while !pub17.host_backed() || held1.iter().any(|rev| !rev.host_backed()) {
        assert!(Instant::now() < deadline, "two-tile backing did not land");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(crate::test_support::max_error(&canonical_pixels(&mut r), &live_two) < 1e-3);
    paint_mut(&mut doc).raster = pub17;
    r.raster_tiers.raster.set_limit(saved_limit, 0);

    let hold_commit = r.prioritize_raster_presentation();
    let held2 = fill_queue(&mut r, &mut doc, 18);
    let one_tile = [make_dab([384.0, 128.0], 24.0, [0.15, 0.25, 0.95, 1.0], 1.0, 1.0)];
    let pub34 = layer_core::raster::RasterRevision::pending();
    submit_unblocked(&mut r, FramePacket {
        dabs: &one_tile,
        dab_batches: &[make_batch(tid, 34, DabBatchKind::Persistent, true, true, 0, 1, style, extent)],
        stamp_publication: Some((tid, &pub34)),
        ..packet(doc.scene(), extent)
    });
    complete(&r);
    assert!(r.stamp.merge_pending(), "final commit must wait while worker queue is full");
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, 1);
    assert!(pub34.try_data().is_none());
    assert!(r.stamp_merge_wait().is_some());
    r.poll_pending(view).unwrap();
    assert!(r.stamp.merge_pending());

    drop(hold_commit);
    let deadline = Instant::now() + Duration::from_secs(30);
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline, "final commit did not finish after worker drained");
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    assert!(matches!(pub34.try_data(), Some(Ok(_))), "final publication failed: {:?}", pub34.try_data());
    while !pub34.host_backed() || held2.iter().any(|rev| !rev.host_backed()) {
        assert!(Instant::now() < deadline, "final backing did not land");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn stamp_backing_error_between_windows_rejects_stroke_and_keeps_canvas_running() {
    use layer_core::Point;
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };

    let extent = [4352u32, 256];
    let color = DocumentColor::default();
    let zoom = 0.25f32;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform {
        revision: 0,
        surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0],
    };

    let mut doc = doc_with_color(extent, color);
    let owner = doc.scene().order()[0];
    let tid = target(&doc);
    doc.working.occurrence = Some(owner);
    doc.working.target = Some(tid);
    let (mut input, consumer) = input_queue(512);
    let r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig {
            enabled: false,
            use_platform_prediction: false,
            ..Default::default()
        })
        .unwrap();

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 48.0;
    brush.grain = None;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.color_rgba_linear = [0.1, 0.75, 0.2, 1.0];
    engine.set_brush(brush.clone()).unwrap();
    engine.render_frame().unwrap();
    engine.backend_mut().wait_idle().unwrap();

    let mut seq = 1u64;
    let mut ts = 10_000_000u64;
    let push_stroke = |engine: &mut CanvasEngine<WgpuRasterizer>, input: &mut layer_engine::InputProducer<PenEvent>, seq: &mut u64, ts: &mut u64, xs: &[f32], lift: bool| {
        for (i, &x) in xs.iter().enumerate() {
            let phase = if i == 0 { PenPhase::Down } else if lift && i + 1 == xs.len() { PenPhase::Up } else { PenPhase::Move };
            input.push(PenEvent {
                device_id: 1, sequence: *seq, timestamp_ns: *ts, view_revision: 0, phase, tool: ToolKind::Pen,
                surface_position: Point { x: x * zoom, y: 128.0 * zoom },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, flags: SampleFlags::PRIMARY,
            }).unwrap();
            *seq += 1; *ts += 10_000_000;
            while engine.has_pending_input() {
                engine.render_frame_at(*ts).unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
        }
    };

    let across: Vec<f32> = (0..17).map(|i| 128.0 + i as f32 * 256.0).collect();
    push_stroke(&mut engine, &mut input, &mut seq, &mut ts, &across, true);
    let deadline = Instant::now() + Duration::from_secs(30);
    while engine.undo_len() < 1 || !engine.document().target_raster(tid).unwrap().host_backed() {
        assert!(Instant::now() < deadline, "stroke 1 did not publish");
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    let cp1 = engine.checkpoint();
    let before_s2 = canonical_pixels(engine.backend_mut());

    brush.color_rgba_linear = [0.9, 0.15, 0.1, 1.0];
    engine.set_brush(brush.clone()).unwrap();
    push_stroke(&mut engine, &mut input, &mut seq, &mut ts, &across, false);
    let used_before_limit = engine.backend().raster_tiers.raster.used();
    let finish_min = engine.backend().stamp_finish_need(tid, None);
    let finish_base = finish_min - engine.backend().stamp_source_reserve_bytes(tid, None);
    engine.backend_mut().paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.clear();
    {
        let b = engine.backend_mut();
        let mut enc = submission::CommandEncoder::new(&b.device, &Default::default());
        b.evict_raster(u64::MAX, &[], &[], &mut enc);
    }
    let used = engine.backend().raster_tiers.raster.used();
    let saved_limit = engine.backend().raster_tiers.raster.limit();
    engine.backend().raster_tiers.raster.set_limit(used + 2 * (25 * 1024 * 1024 - finish_base), 0);

    let hold_first = engine.backend().prioritize_raster_presentation();
    input.push(PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: 0, phase: PenPhase::Up, tool: ToolKind::Pen,
        surface_position: Point { x: 4224.0 * zoom, y: 128.0 * zoom },
        pressure: 0.0, tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, flags: SampleFlags::PRIMARY,
    }).unwrap();
    seq += 1; ts += 10_000_000;
    while engine.has_pending_input() {
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    while engine.backend().stamp.merging.as_ref().is_some_and(|m| m.next_page < 16) {
        assert!(Instant::now() < deadline, "window 1 did not encode");
        engine.backend_mut().wait_idle().unwrap();
        engine.backend_mut().poll_pending(fit_view).unwrap();
    }
    engine.backend_mut().wait_idle().unwrap();
    {
        let m = engine.backend().stamp.merging.as_ref().expect("window 2 must wait while window 1 is held");
        assert_eq!(m.max_destinations, 16);
        assert_eq!(m.next_page, 16);
        let _ = m.destinations[0].tile.as_ref().unwrap().fail(layer_core::raster::RasterFailure::Failed("window 1 save failed".into()));
    }
    engine.backend().raster.as_ref().unwrap().set_backing_error(Some("window 1 save failed".into()));
    engine.backend_mut().poll_pending(fit_view).expect("recoverable backing error between windows must not stop the canvas");
    drop(hold_first);
    ts += 10_000_000;
    engine.render_frame_at(ts).expect("canvas must keep running after backing error");
    engine.backend_mut().wait_idle().unwrap();

    let failures = engine.take_stamp_failures();
    assert_eq!(failures.len(), 1, "rejection notice must appear once: {failures:?}");
    assert!(failures[0].contains("window 1 save failed"), "notice must name failure: {failures:?}");
    assert!(!engine.backend().stamp.merge_pending());
    assert!(!engine.backend().has_pending_submission());
    assert_eq!(engine.checkpoint(), cp1);
    assert_eq!(engine.undo_len(), 1);
    assert_eq!(engine.redo_len(), 0);
    assert_eq!(canonical_pixels(engine.backend_mut()), before_s2, "document and canvas must keep stroke 1 pixels");
    for m in 0..StorageMode::COUNT {
        if let Some(pool) = &engine.backend().stamp.pools[m] {
            assert_eq!(pool.active_slots(), 0, "failed merge leaked slots in pool {m}");
        }
    }
    assert!(engine.backend().raster_tiers.raster.used() <= used_before_limit + 2 * 1024 * 1024, "failed merge leaked raster budget");

    engine.backend().raster_tiers.raster.set_limit(saved_limit, 0);
    brush.color_rgba_linear = [0.1, 0.2, 0.95, 1.0];
    engine.set_brush(brush).unwrap();
    push_stroke(&mut engine, &mut input, &mut seq, &mut ts, &[128.0, 256.0, 384.0], true);
    let deadline = Instant::now() + Duration::from_secs(30);
    while engine.undo_len() < 2 || !engine.document().target_raster(tid).unwrap().host_backed() {
        assert!(Instant::now() < deadline, "next stroke after recovery did not publish");
        ts += 10_000_000;
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(engine.take_stamp_failures().is_empty());
    let after_s3 = canonical_pixels(engine.backend_mut());
    let left = pixel_at(&after_s3, extent[0], 128, 128);
    let right = pixel_at(&after_s3, extent[0], 4224, 128);
    assert!(left[2] > 0.6 && left[0] < 0.2, "next stroke must paint blue at left: {left:?}");
    assert!(right[1] > 0.5 && right[0] < 0.2, "earlier green stroke must remain at right: {right:?}");

    let hold_stop = engine.backend().prioritize_raster_presentation();
    push_stroke(&mut engine, &mut input, &mut seq, &mut ts, &across, false);
    engine.backend_mut().paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.clear();
    {
        let b = engine.backend_mut();
        let mut enc = submission::CommandEncoder::new(&b.device, &Default::default());
        b.evict_raster(u64::MAX, &[], &[], &mut enc);
    }
    let stop_used = engine.backend().raster_tiers.raster.used();
    engine.backend().raster_tiers.raster.set_limit(stop_used + 2 * (25 * 1024 * 1024 - finish_base), 0);
    input.push(PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: 0, phase: PenPhase::Up, tool: ToolKind::Pen,
        surface_position: Point { x: 4224.0 * zoom, y: 128.0 * zoom },
        pressure: 0.0, tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, flags: SampleFlags::PRIMARY,
    }).unwrap();
    ts += 10_000_000;
    while engine.has_pending_input() {
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    while engine.backend().stamp.merging.as_ref().is_some_and(|m| m.next_page < 16) {
        assert!(Instant::now() < deadline, "stopped test window 1 did not encode");
        engine.backend_mut().wait_idle().unwrap();
        engine.backend_mut().poll_pending(fit_view).unwrap();
    }
    engine.backend_mut().wait_idle().unwrap();
    let _ = engine.backend().stamp.merging.as_ref().unwrap().destinations[0].tile.as_ref().unwrap()
        .fail(layer_core::raster::RasterFailure::Stopped("device lost".into()));
    assert!(matches!(engine.backend_mut().poll_pending(fit_view), Err(GpuRasterError::Effect(ref msg)) if msg.contains("device lost")));
    drop(hold_stop);
}

#[test]
fn failed_stored_tile_in_later_window_rejects_stroke_once_and_keeps_canvas_running() {
    use layer_core::Point;
    use layer_core::raster::{RasterPlane, TileKey};
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use layer_render::CanvasRenderer;

    let extent = [4352u32, 256];
    let color = DocumentColor::default();
    let zoom = 0.25f32;
    let mut fit_view = crate::test_support::view([
        (extent[0] as f32 * zoom).round() as u32,
        (extent[1] as f32 * zoom).round() as u32,
    ]);
    fit_view.document_to_surface = [zoom, 0.0, 0.0, zoom, 0.0, 0.0];
    let view_xform = ViewTransform { revision: 0, surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0] };

    let mut doc = doc_with_color(extent, color);
    let owner = doc.scene().order()[0];
    let tid = target(&doc);
    doc.working.occurrence = Some(owner);
    doc.working.target = Some(tid);
    let (mut input, consumer) = input_queue(512);
    let r = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, fit_view, view_xform).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, use_platform_prediction: false, ..Default::default() }).unwrap();

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 48.0;
    brush.grain = None;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.color_rgba_linear = [0.1, 0.75, 0.2, 1.0];
    engine.set_brush(brush.clone()).unwrap();

    let mut seq = 1u64;
    let mut ts = 10_000_000u64;
    let step = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        engine.backend_mut().poll_startup().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        engine.render_frame_at(*ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        *ts += 10_000_000;
    };
    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            step(engine, ts);
            if engine.backend().artwork_frame.is_some()
                && !engine.has_active_stroke()
                && !engine.has_pending_input()
                && !engine.has_pending_document_edits()
                && !engine.raster_backing_pending()
                && !engine.backend().has_pending_submission()
                && !engine.backend().stamp.merge_pending()
                && engine.backend().next_frame() == layer_render::FrameDemand::Wait
            {
                return;
            }
            assert!(Instant::now() < deadline, "did not settle: {:?}", engine.backend().outstanding_terms());
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let push_stroke = |engine: &mut CanvasEngine<WgpuRasterizer>, input: &mut layer_engine::InputProducer<PenEvent>, seq: &mut u64, ts: &mut u64, xs: &[f32], lift: bool| {
        for (i, &x) in xs.iter().enumerate() {
            let phase = if i == 0 { PenPhase::Down } else if lift && i + 1 == xs.len() { PenPhase::Up } else { PenPhase::Move };
            input.push(PenEvent {
                device_id: 1, sequence: *seq, timestamp_ns: *ts, view_revision: 0, phase, tool: ToolKind::Pen,
                surface_position: Point { x: x * zoom, y: 128.0 * zoom },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, flags: SampleFlags::PRIMARY,
            }).unwrap();
            *seq += 1; *ts += 10_000_000;
            while engine.has_pending_input() {
                engine.render_frame_at(*ts).unwrap();
                engine.backend_mut().wait_idle().unwrap();
            }
        }
    };

    settle(&mut engine, &mut ts);
    let across: Vec<f32> = (0..17).map(|i| 128.0 + i as f32 * 256.0).collect();
    push_stroke(&mut engine, &mut input, &mut seq, &mut ts, &across, true);
    settle(&mut engine, &mut ts);
    let rev1 = engine.document().target_raster(tid).unwrap().clone();
    let cp1 = engine.checkpoint();
    let blob16 = rev1.try_data().unwrap().unwrap().tiles[&TileKey { plane: RasterPlane::Color, coordinate: [16, 0] }]
        .wait_backing().unwrap();

    brush.color_rgba_linear = [0.9, 0.15, 0.1, 1.0];
    engine.set_brush(brush.clone()).unwrap();
    push_stroke(&mut engine, &mut input, &mut seq, &mut ts, &across, false);
    engine.backend_mut().paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.retain(|p| p.coordinate != [16, 0]);
    let space = engine.document().composition().color.space;
    let display = engine.backend().scene_tiers.display.clone();
    engine.backend_mut().source_tiles = std::cell::RefCell::new(crate::scene::sources::DecodedTiles::within(&display, space));
    engine.backend_mut().memory.invalidate_limits();
    engine.backend_mut().refresh_memory_limits();
    engine.backend_mut().set_preparation_wake(Arc::new(|| {}));
    engine.backend_mut().failed_raster_tiles.push((Arc::downgrade(&blob16), space, space, "tile 16 decode failed".into()));

    input.push(PenEvent {
        device_id: 1, sequence: seq, timestamp_ns: ts, view_revision: 0, phase: PenPhase::Up, tool: ToolKind::Pen,
        surface_position: Point { x: 4224.0 * zoom, y: 128.0 * zoom },
        pressure: 0.0, tilt_radians: [0.0; 2], twist_radians: 0.0, distance: 0.0, flags: SampleFlags::PRIMARY,
    }).unwrap();
    seq += 1; ts += 10_000_000;
    while engine.has_pending_input() {
        engine.render_frame_at(ts).unwrap();
        engine.backend_mut().wait_idle().unwrap();
    }
    assert!(engine.backend().stamp.merge_pending(), "window 1 should finish leaving tile 16 for window 2");
    assert_eq!(engine.backend().stamp.merging.as_ref().unwrap().next_page, 16);

    let mut rejected = Vec::new();
    for _ in 0..40 {
        rejected.extend(engine.take_stamp_failures());
        if !rejected.is_empty() && !engine.has_pending_document_edits() && !engine.backend().has_pending_submission() && !engine.backend().stamp.merge_pending() && engine.backend().next_frame() == layer_render::FrameDemand::Wait {
            break;
        }
        step(&mut engine, &mut ts);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(rejected.len(), 1, "failed stored tile in window 2 must reject once, got {rejected:?}; terms={:?}", engine.backend().outstanding_terms());
    assert!(rejected[0].contains("tile 16 decode failed"), "notice must name tile 16 failure: {rejected:?}");
    assert_eq!(engine.document().target_raster(tid).unwrap().identity(), rev1.identity());
    assert_eq!(engine.checkpoint(), cp1);
    assert_eq!(engine.undo_len(), 1);
    assert!(!engine.backend().has_stamp_overlay(tid));
    assert!(!engine.backend().stamp.merge_pending());
    assert!(!engine.backend().has_pending_submission());
    assert_eq!(engine.backend().next_frame(), layer_render::FrameDemand::Wait, "canvas must not stay busy: {:?}", engine.backend().outstanding_terms());
    for _ in 0..3 {
        step(&mut engine, &mut ts);
        assert!(engine.take_stamp_failures().is_empty(), "failure notice must only fire once");
        assert_eq!(engine.backend().next_frame(), layer_render::FrameDemand::Wait, "canvas must remain idle: {:?}", engine.backend().outstanding_terms());
    }

    brush.color_rgba_linear = [0.1, 0.2, 0.95, 1.0];
    engine.set_brush(brush).unwrap();
    push_stroke(&mut engine, &mut input, &mut seq, &mut ts, &[128.0, 256.0, 384.0], true);
    settle(&mut engine, &mut ts);
    assert!(engine.take_stamp_failures().is_empty());
    assert_eq!(engine.undo_len(), 2);
    assert_ne!(engine.document().target_raster(tid).unwrap().identity(), rev1.identity());
}

#[test]
fn second_stamp_stroke_paints_after_300_page_first_stroke_while_worker_is_held() {
    use crate::layer_tests::placement::{paint_document, target};
    use layer_core::{
        DefaultBrushPreset, DeviceMemoryFacts, MemoryBudget, MemoryFacts, Point, default_brush,
    };
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use layer_render::CanvasRenderer;
    use std::time::{Duration, Instant};

    let extent = [5120u32, 3840];
    let zoom = 0.125f32;
    let mut doc = paint_document(extent, "Wide");
    let working = doc.scene().order()[0];
    let tid = target(&doc);
    doc.working.occurrence = Some(working);
    doc.working.target = Some(tid);
    let view = layer_render::ViewState {
        width_px: (extent[0] as f32 * zoom) as u32,
        height_px: (extent[1] as f32 * zoom) as u32,
        document_to_surface: [zoom, 0.0, 0.0, zoom, 0.0, 0.0],
    };
    let inv = ViewTransform { revision: 0, surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0] };
    let (mut input, consumer) = input_queue(512);
    let budget = MemoryBudget::with_facts(MemoryFacts {
        host_default_bytes: Some(4 << 30),
        override_bytes: Some(4 << 30),
        ..Default::default()
    });
    let facts = DeviceMemoryFacts { budget_bytes: Some(4 << 30), unified: true, ..Default::default() };
    let r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget).unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();

    let mut seq = 1u64;
    let mut ts = 10_000_000u64;
    let step = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        engine.backend_mut().poll_startup().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        engine.render_frame_at(*ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        engine.backend_mut().wait_idle().unwrap();
        *ts += 10_000_000;
    };
    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            step(engine, ts);
            if engine.backend().artwork_frame.is_some()
                && !engine.has_active_stroke()
                && !engine.has_pending_input()
                && !engine.has_pending_document_edits()
                && !engine.raster_backing_pending()
                && !engine.backend().has_pending_submission()
                && !engine.backend().stamp.merge_pending()
                && engine.backend().next_frame() == layer_render::FrameDemand::Wait
            {
                return;
            }
            assert!(Instant::now() < deadline, "did not settle: {:?}", engine.backend().outstanding_terms());
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    let push_point = |input: &mut layer_engine::InputProducer<PenEvent>,
                      seq: &mut u64,
                      ts: &mut u64,
                      phase: PenPhase,
                      x: f32,
                      y: f32| {
        input.push(PenEvent {
            device_id: 1,
            sequence: *seq,
            timestamp_ns: *ts,
            view_revision: 0,
            phase,
            tool: ToolKind::Pen,
            surface_position: Point { x: x * zoom, y: y * zoom },
            pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            flags: SampleFlags::PRIMARY,
        }).unwrap();
        *seq += 1;
        *ts += 10_000_000;
    };

    settle(&mut engine, &mut ts);
    let rev0_id = engine.document().target_raster(tid).unwrap().identity();
    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 780.0;
    brush.grain = None;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.color_rgba_linear = [0.9, 0.15, 0.1, 1.0];
    engine.set_brush(brush.clone()).unwrap();

    let rows = [256.0f32, 1024.0, 1792.0, 2560.0, 3328.0];
    let mut first = true;
    for (row_idx, &y) in rows.iter().enumerate() {
        let mut xs: Vec<f32> = (0..=16).map(|i| 160.0 + i as f32 * 300.0).collect();
        if row_idx % 2 == 1 {
            xs.reverse();
        }
        for x in xs {
            push_point(&mut input, &mut seq, &mut ts, if first { PenPhase::Down } else { PenPhase::Move }, x, y);
            first = false;
            while engine.has_pending_input() {
                engine.render_frame_at(ts).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                ts += 10_000_000;
            }
        }
    }
    let stroke1_pages = engine.backend().stamp.active.as_ref().expect("first stroke active").committed_pages.len();
    assert_eq!(stroke1_pages, 300, "first stroke must cover 300 pages");
    let stroke1_id = engine.backend().stamp.active.as_ref().unwrap().stroke_id;

    let hold_worker = engine.backend().prioritize_raster_presentation();
    push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 4960.0, 3328.0);
    while engine.has_pending_input() {
        step(&mut engine, &mut ts);
    }
    brush.diameter = 48.0;
    brush.color_rgba_linear = [0.1, 0.2, 0.95, 1.0];
    engine.set_brush(brush).unwrap();
    push_point(&mut input, &mut seq, &mut ts, PenPhase::Down, 256.0, 256.0);
    push_point(&mut input, &mut seq, &mut ts, PenPhase::Move, 384.0, 256.0);

    let mut stale_turns = 0usize;
    let mut last_cursor = 0usize;
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        step(&mut engine, &mut ts);
        if engine.backend().stamp.active.as_ref().is_some_and(|a| a.stroke_id != stroke1_id && !a.committed_pages.is_empty()) {
            break;
        }
        let cursor = engine.backend().stamp.merging.as_ref().map_or(usize::MAX, |m| m.next_page);
        if cursor == last_cursor {
            stale_turns += 1;
            if stale_turns >= 12 {
                break;
            }
        } else {
            last_cursor = cursor;
            stale_turns = 0;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    let backend_rev1 = engine.backend().raster.as_ref().unwrap().targets[&tid].revision.clone();
    assert!(
        engine.backend().stamp.active.as_ref().is_some_and(|a| a.stroke_id != stroke1_id && !a.committed_pages.is_empty()),
        "second stroke must paint its first dabs while worker is held \
         (merge_pending={}, next_page={:?}, max_destinations={:?}, raster_ready={}, rev1_backed={})",
        engine.backend().stamp.merge_pending(),
        engine.backend().stamp.merging.as_ref().map(|m| m.next_page),
        engine.backend().stamp.merging.as_ref().map(|m| m.max_destinations),
        engine.backend().raster_ready(),
        backend_rev1.host_backed(),
    );
    assert!(!engine.backend().stamp.merge_pending());
    assert!(engine.backend().raster_ready(), "finished stroke must leave pen-down open");
    assert!(engine.backend().raster_can_accept((240 - 75) << 20));
    assert!(!engine.backend().raster_can_accept(((240 - 75) << 20) + 1));
    assert_ne!(backend_rev1.identity(), rev0_id, "first stroke must have switched to its new revision before second stroke paints");
    assert!(matches!(backend_rev1.try_data(), Some(Ok(_))), "first stroke must have published its tile index before second stroke paints");
    assert!(!backend_rev1.host_backed(), "worker must still be held when second stroke paints its first dabs");

    drop(hold_worker);
    push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 384.0, 256.0);
    settle(&mut engine, &mut ts);
    assert!(engine.take_stamp_failures().is_empty());
    assert_eq!(engine.metrics().stroke_memory_refusals, 0);
    assert_eq!(engine.undo_len(), 2);
    assert!(engine.document().target_raster(tid).unwrap().host_backed());
}

#[test]
fn a_finishing_stroke_steps_through_what_is_free_instead_of_page_by_page_under_a_low_cache_limit() {
    let [window, _] = finish_windows_under_a_low_cache_limit(1367, 1367);
    assert!(window >= 32, "{window} of 64 pages at a time although {} MiB are free above the reserve", 1367 - 1024);
}

#[test]
fn a_finishing_stroke_takes_larger_steps_once_memory_frees_up() {
    let [first, widest] = finish_windows_under_a_low_cache_limit(939, 1367);
    assert!(first < 8, "a stroke that ends below the reserve starts in small steps: {first}");
    assert!(widest >= 32, "the finish stays at {widest} of 64 pages at a time although memory freed up");
}

fn finish_windows_under_a_low_cache_limit(at_lift: u64, later: u64) -> [usize; 2] {
    use layer_core::{DeviceMemoryFacts, MemoryBudget, MemoryClass, MemoryFacts, MemoryOwnerKind, MemoryReport};
    const MIB: u64 = 1 << 20;
    let extent = [2048u32, 2048];
    let color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let doc = doc_with_color(extent, color);
    let tid = target(&doc);
    let facts = MemoryFacts { total_bytes: Some(7939 * MIB), available_bytes: Some(at_lift * MIB), ..Default::default() };
    let budget = MemoryBudget::with_facts(facts);
    let device = DeviceMemoryFacts { budget_bytes: Some(3969 * MIB), unified: true, ..Default::default() };
    let mut r = crate::memory::memory_tests::renderer_in_budget(color, device, budget.clone()).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs: Vec<Dab> = (0..64)
        .map(|i| make_dab([(i % 8) as f32 * 256.0 + 128.0, (i / 8) as f32 * 256.0 + 128.0], 32.0, [0.85, 0.2, 0.15, 1.0], 1.0, 1.0))
        .collect();
    submit_ready(&mut r, FramePacket {
        reset_layers: true,
        dabs: &dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);

    let other = budget.register_owner(MemoryOwnerKind::Other, MemoryClass::Pinned, Some(budget.snapshot().devices[0].device));
    r.publish_memory();
    budget.flush_reports();
    let held = budget.ram_limit_bytes().saturating_sub(budget.snapshot().ram_physical_bytes).saturating_sub(24 * MIB);
    other.report(MemoryReport { gpu_bytes: held, pinned_gpu_bytes: held, ..Default::default() });
    budget.flush_reports();
    budget.update_ram(facts, 1_000);
    r.memory.invalidate_limits();
    r.refresh_memory_limits();
    let low = budget.ram_limit_bytes();
    let headroom = r.raster_tiers.raster.headroom(crate::residency::Class::Authored);
    assert!(headroom < 48 * MIB, "the limit must leave no room for the whole stroke: {headroom}");

    let published = layer_core::raster::RasterRevision::pending();
    let view = packet(doc.scene(), extent).view;
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
        stamp_publication: Some((tid, &published)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    let window = |r: &WgpuRasterizer| r.stamp.merging.as_ref().map(|merging| merging.max_destinations);
    let first = window(&r).unwrap_or(64);
    let mut widest = first;
    let risen = budget.ram_limit_bytes();
    assert!(risen <= low + (at_lift.saturating_sub(1024)) * MIB);
    for now_ms in [2_000, 3_000, 4_000] {
        budget.update_ram(MemoryFacts { available_bytes: Some(later * MIB), ..facts }, now_ms);
    }

    let deadline = Instant::now() + Duration::from_secs(60);
    while r.stamp.merge_pending() || r.has_pending_submission() || !published.host_backed() {
        assert!(Instant::now() < deadline);
        complete(&r);
        r.poll_pending(view).unwrap();
        widest = widest.max(window(&r).unwrap_or(0));
    }
    [first, widest]
}

#[test]
fn stamp_window_grows_into_half_fresh_headroom_without_eviction_and_respects_worker_tail_limit() {
    let extent = [2048u32, 2048];
    let f32_color = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::F32 };
    let mut doc = doc_with_color(extent, f32_color);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(f32_color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs: Vec<Dab> = (0..64)
        .map(|i| make_dab([(i % 8) as f32 * 256.0 + 128.0, (i / 8) as f32 * 256.0 + 128.0], 32.0, [0.85, 0.2, 0.15, 1.0], 1.0, 1.0))
        .collect();
    let pub_warm = layer_core::raster::RasterRevision::pending();
    submit_settled(&mut r, FramePacket {
        reset_layers: true,
        dabs: &dabs[..16],
        dab_batches: &[make_batch(tid, 10, DabBatchKind::Persistent, true, true, 0, 16, style.clone(), extent)],
        stamp_publication: Some((tid, &pub_warm)),
        ..packet(doc.scene(), extent)
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    while !pub_warm.host_backed() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    paint_mut(&mut doc).raster = pub_warm;

    submit_ready(&mut r, FramePacket {
        dabs: &dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    let paint_pages_before = r.paint_layers.iter().find(|l| l.id == tid).unwrap().pages.len();
    assert_eq!(paint_pages_before, 16, "16 warm evictable paint pages must be resident before pen-up");
    let display_before = r.scene_tiers.display.used();
    let used_before = r.raster_tiers.raster.used();
    let saved_limit = r.raster_tiers.raster.limit();
    let fresh = 24 * 1024 * 1024;
    r.raster_tiers.raster.set_limit(used_before + fresh, 0);
    let pub_tight = layer_core::raster::RasterRevision::pending();
    let view = packet(doc.scene(), extent).view;
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
        stamp_publication: Some((tid, &pub_tight)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    let peak_tight = r.raster_tiers.raster.used();
    let tight_k = r.stamp.merging.as_ref().expect("tight 64-page F32 stroke must merge in windows").max_destinations;
    assert!(tight_k > 1 && tight_k < 64, "continuous half-headroom window must shrink smoothly: K={tight_k}");
    assert!(
        peak_tight <= used_before + fresh / 2,
        "optional window must stay within half of fresh headroom ({peak_tight} > {} + {})",
        used_before,
        fresh / 2,
    );
    assert_eq!(
        r.paint_layers.iter().find(|l| l.id == tid).unwrap().pages.len(),
        paint_pages_before,
        "optional window admission must not evict warm paint pages",
    );
    assert!(
        r.scene_tiers.display.used() >= display_before,
        "optional window admission must not trim display pages ({} < {display_before})",
        r.scene_tiers.display.used(),
    );
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline);
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    while !pub_tight.host_backed() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    paint_mut(&mut doc).raster = pub_tight;
    r.raster_tiers.raster.set_limit(saved_limit, 0);

    submit_ready(&mut r, FramePacket {
        dabs: &dabs[..4],
        dab_batches: &[make_batch(tid, 11, DabBatchKind::Persistent, true, false, 0, 4, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    let zero_headroom_used = r.raster_tiers.raster.used();
    r.raster_tiers.raster.set_limit(zero_headroom_used, 0);
    let pub_zero = layer_core::raster::RasterRevision::pending();
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 11, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
        stamp_publication: Some((tid, &pub_zero)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    assert_eq!(
        r.stamp.merging.as_ref().expect("zero-headroom 4-page stroke must shrink to K=1").max_destinations,
        1,
        "zero fresh headroom must shrink window down to one page",
    );
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline);
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    while !pub_zero.host_backed() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    paint_mut(&mut doc).raster = pub_zero;
    r.raster_tiers.raster.set_limit(saved_limit, 0);

    let hold = r.prioritize_raster_presentation();
    let mut held_revs = Vec::new();
    for i in 0..3u64 {
        let rev = layer_core::raster::RasterRevision::pending();
        submit_ready(&mut r, FramePacket {
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 2 + i, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent)],
            stamp_publication: Some((tid, &rev)),
            ..packet(doc.scene(), extent)
        }).unwrap();
        while r.stamp.merge_pending() || r.has_pending_submission() {
            assert!(Instant::now() < deadline);
            complete(&r);
            r.poll_pending(view).unwrap();
        }
        paint_mut(&mut doc).raster = rev.clone();
        held_revs.push(rev);
    }
    assert!(r.raster_ready(), "192 MiB held in worker must leave pen-down open");
    assert!(!r.raster_can_accept(64 << 20), "192 + 64 MiB tail exceeds 240 MiB worker limit");

    let rev_tail = layer_core::raster::RasterRevision::pending();
    submit_ready(&mut r, FramePacket {
        dabs: &dabs,
        dab_batches: &[make_batch(tid, 5, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style, extent)],
        stamp_publication: Some((tid, &rev_tail)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    for _ in 0..8 {
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    assert!(r.stamp.merge_pending(), "64 MiB tail above 240 MiB worker limit must wait before committing");
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, 64);
    assert!(rev_tail.try_data().is_none());
    assert!(r.stamp_merge_wait().is_some());
    assert!(r.raster_ready(), "holding the tail must keep worker below 240 MiB");

    drop(hold);
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline);
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    assert!(matches!(rev_tail.try_data(), Some(Ok(_))));
    assert!(r.raster_ready(), "finished stroke must leave worker ready for next pen-down");
    while !rev_tail.host_backed() || held_revs.iter().any(|rev| !rev.host_backed()) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn stamp_capture_parts_keep_full_readbacks_and_wait_for_full_part_credit() {
    let extent = [6400u32, 256];
    let mut doc = doc_with_color(extent, DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 });
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();

    let dest_bytes = r.stamp_dest_bytes(false);
    let min_cap = r.stamp_capture_minimum(false).unwrap();
    let full_part = r.stamp_capture_part_bytes(256, false);
    assert_eq!(full_part, (16 + 64 + 1) << 20);
    let big = r.stamp_window_plan(layer_core::raster::MAX_PUBLICATION_BYTES, 1339, dest_bytes, false).unwrap();
    assert_eq!(big.max_destinations, 862);
    assert_eq!(big.part_tiles, 256);
    assert_eq!(big.capture_bytes, 2 * full_part);
    for pages in [1usize, 2, 3, 5, 16, 17, 25, 300, 1339] {
        for total in [
            dest_bytes + min_cap,
            dest_bytes * 4 + 2 * r.stamp_capture_part_bytes(2, false),
            25 << 20,
            layer_core::raster::MAX_PUBLICATION_BYTES,
        ] {
            let plan = r.stamp_window_plan(total, pages, dest_bytes, false).unwrap();
            let part = r.stamp_capture_part_bytes(pages.min(plan.part_tiles), false);
            assert!(
                part <= plan.capture_bytes,
                "pages={pages} total={total}: part {part} > capture_bytes {}",
                plan.capture_bytes,
            );
            assert!(plan.capture_bytes + (plan.max_destinations as u64) * dest_bytes <= total);
        }
    }

    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs: Vec<Dab> = (0..25)
        .map(|i| {
            let t = i as f32 / 24.0;
            make_dab([i as f32 * 256.0 + 128.0, 128.0], 36.0, [0.9 - 0.5 * t, 0.2 + 0.4 * t, 0.15 + 0.6 * t, 1.0], 1.0, 1.0)
        })
        .collect();
    let pub_ref = layer_core::raster::RasterRevision::pending();
    submit_settled(&mut r, FramePacket {
        reset_layers: true,
        dabs: &dabs,
        dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent)],
        stamp_publication: Some((tid, &pub_ref)),
        ..packet(doc.scene(), extent)
    });
    let deadline = Instant::now() + Duration::from_secs(60);
    while !pub_ref.host_backed() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    let expected = canonical_pixels(&mut r);

    submit_ready(&mut r, FramePacket {
        reset_layers: true,
        dabs: &dabs,
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    let used = r.raster_tiers.raster.used();
    let saved_limit = r.raster_tiers.raster.limit();
    let finish_base = dest_bytes + min_cap;
    r.raster_tiers.raster.set_limit(used + 2 * ((25 << 20) - finish_base), 0);
    let hold = r.prioritize_raster_presentation();
    let pub_rev = layer_core::raster::RasterRevision::pending();
    let view = packet(doc.scene(), extent).view;
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
        stamp_publication: Some((tid, &pub_rev)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    while r.stamp.merging.as_ref().is_some_and(|m| m.next_page < 16) {
        assert!(Instant::now() < deadline);
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    let tile_bytes = r.native_key_bytes(layer_core::raster::TileKey {
        plane: layer_core::raster::RasterPlane::Color,
        coordinate: [0; 2],
    });
    {
        let m = r.stamp.merging.as_ref().expect("25-page stroke must wait at page 16");
        assert_eq!(m.max_destinations, 16);
        assert_eq!(m.capture_part_tiles, 8);
        assert_eq!(m.next_page, 16);
        assert_eq!(m.capture.as_ref().unwrap().window_capacity(tile_bytes), 0);
        assert_eq!(m.capture.as_ref().unwrap().output_count(), 0);
        assert_eq!(m.capture.as_ref().unwrap().available_bytes(m.returned.as_ref().unwrap()), 0);
    }
    assert!(r.stamp_merge_wait().is_some());

    r.raster_tiers.raster.set_limit(saved_limit, 0);
    let part8 = r.stamp_capture_part_bytes(8, false);
    let drip_bytes = 2 << 20;
    assert!(drip_bytes >= min_cap && drip_bytes < part8);
    let drip = r.admit_raster_working(drip_bytes, crate::frame_demand::Allowance::Fresh).unwrap();
    r.stamp.merging.as_ref().unwrap().returned.as_ref().unwrap().lock().unwrap().merge(drip);
    assert!(r.stamp_merge_wait().is_some(), "partial chunk credit below one full part must keep waiting");
    let remove = r.stamp.merging.as_ref().unwrap().returned.as_ref().unwrap().lock().unwrap().split(drip_bytes).unwrap();
    r.commit_raster_working(remove);

    let probe_alloc = r.admit_raster_working(part8, crate::frame_demand::Allowance::Fresh).unwrap();
    let (mut probe_cap, probe_ret) = r.open_stamp_capture(probe_alloc, 8, 25, 8, false).unwrap();
    assert_eq!(probe_cap.window_capacity(tile_bytes), 8);
    let held_part = probe_cap.flush_stamp_window(&probe_ret);
    let left_after_flush = probe_cap.available_bytes(&probe_ret);
    assert!(left_after_flush >= min_cap && left_after_flush < part8);
    assert!(
        !r.reopen_stamp_capture(&mut probe_cap, &probe_ret, 9, 8, false).unwrap(),
        "partial credit >= minimum but < full part must not open a fragmented batch"
    );
    let missing = part8 - left_after_flush;
    let part_short = r.admit_raster_working(missing - 1, crate::frame_demand::Allowance::Fresh).unwrap();
    probe_ret.lock().unwrap().merge(part_short);
    assert!(
        !r.reopen_stamp_capture(&mut probe_cap, &probe_ret, 9, 8, false).unwrap(),
        "credit one byte below one full part must not open a fragmented batch"
    );
    assert_eq!(probe_cap.window_capacity(tile_bytes), 0);
    let last_byte = r.admit_raster_working(1, crate::frame_demand::Allowance::Fresh).unwrap();
    probe_ret.lock().unwrap().merge(last_byte);
    assert!(
        r.reopen_stamp_capture(&mut probe_cap, &probe_ret, 9, 8, false).unwrap(),
        "exact full-part credit must open the next full part"
    );
    assert_eq!(probe_cap.window_capacity(tile_bytes), 8);
    let mut reclaim = r.admit_raster_working(0, crate::frame_demand::Allowance::Fresh).unwrap();
    probe_cap.reclaim_into(&mut reclaim, &probe_ret);
    r.commit_raster_working(reclaim);
    drop(held_part);

    drop(hold);
    while r.stamp.merge_pending() || r.has_pending_submission() {
        assert!(Instant::now() < deadline);
        complete(&r);
        r.poll_pending(view).unwrap();
    }
    while !pub_rev.host_backed() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(canonical_pixels(&mut r), expected);
    paint_mut(&mut doc).raster = pub_rev;
}

#[test]
fn stamp_finish_completes_one_page_at_a_time_when_only_minimum_fits() {
    for (depth, pages) in [(SampleDepth::U8, 10usize), (SampleDepth::F32, 6usize)] {
        let extent = [pages as u32 * 256, 256];
        let color = DocumentColor { space: RgbSpace::Srgb, depth };
        let doc = doc_with_color(extent, color);
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
        let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        let dabs: Vec<Dab> = (0..pages)
            .map(|i| {
                let t = i as f32 / (pages - 1) as f32;
                make_dab(
                    [i as f32 * 256.0 + 128.0, 128.0],
                    44.0,
                    [0.85 - 0.5 * t, 0.2 + 0.5 * t, 0.15 + 0.65 * t, 1.0],
                    1.0,
                    1.0,
                )
            })
            .collect();
        let deadline = Instant::now() + Duration::from_secs(60);

        let pub_ref = layer_core::raster::RasterRevision::pending();
        submit_settled(&mut r, FramePacket {
            reset_layers: true,
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, dabs.len() as u32, style.clone(), extent)],
            stamp_publication: Some((tid, &pub_ref)),
            ..packet(doc.scene(), extent)
        });
        while !pub_ref.host_backed() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        let expected_pixels = canonical_pixels(&mut r);
        let expected_tiles: std::collections::BTreeMap<_, _> = pub_ref
            .wait_data()
            .unwrap()
            .tiles
            .iter()
            .map(|(k, t)| (*k, t.wait_backing().unwrap().decode_on_worker().unwrap().to_vec()))
            .collect();

        submit_ready(&mut r, FramePacket {
            reset_layers: true,
            dabs: &dabs,
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, dabs.len() as u32, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        complete(&r);
        let used = r.raster_tiers.raster.used();
        let saved_limit = r.raster_tiers.raster.limit();
        r.raster_tiers.raster.set_limit(used, 0);
        let pub_tight = layer_core::raster::RasterRevision::pending();
        let view = packet(doc.scene(), extent).view;
        submit_ready(&mut r, FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style, extent)],
            stamp_publication: Some((tid, &pub_tight)),
            ..packet(doc.scene(), extent)
        }).unwrap();
        {
            let m = r.stamp.merging.as_ref().expect("one-page tight finish must merge in windows");
            assert_eq!(m.max_destinations, 1, "depth={depth:?}");
            assert_eq!(m.capture_part_tiles, 1, "depth={depth:?}");
            assert_eq!(m.next_page, 1, "depth={depth:?}");
        }
        while r.stamp.merge_pending() || r.has_pending_submission() {
            assert!(Instant::now() < deadline, "one-page tight finish hung (depth={depth:?})");
            complete(&r);
            r.poll_pending(view).unwrap();
            std::thread::sleep(Duration::from_millis(1));
        }
        while !pub_tight.host_backed() {
            assert!(Instant::now() < deadline, "one-page tight finish backing hung (depth={depth:?})");
            std::thread::sleep(Duration::from_millis(1));
        }
        r.raster_tiers.raster.set_limit(saved_limit, 0);

        let actual_tiles: std::collections::BTreeMap<_, _> = pub_tight
            .wait_data()
            .unwrap()
            .tiles
            .iter()
            .map(|(k, t)| (*k, t.wait_backing().unwrap().decode_on_worker().unwrap().to_vec()))
            .collect();
        assert_eq!(actual_tiles, expected_tiles, "depth={depth:?}");
        assert_eq!(canonical_pixels(&mut r), expected_pixels, "depth={depth:?}");
    }
}

fn assert_stamp_stroke_finishes_over_cold_base_when_lane_is_pinned(offset_photo: bool, expected_undo: usize) {
    use crate::layer_tests::placement::{paint_document, paint_mut, target};
    use layer_core::authored::PaintBase;
    use layer_core::color::source::rgba8_source;
    use layer_core::raster::TileKey;
    use layer_core::{
        DefaultBrushPreset, DeviceMemoryFacts, MemoryBudget, MemoryClass, MemoryFacts, MemoryOwnerKind, MemoryReport,
        Point, default_brush,
    };
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use layer_render::CanvasRenderer;
    use std::collections::BTreeMap;
    use std::time::{Duration, Instant};

    let pin_both_pools = |r: &mut WgpuRasterizer| {
        let mut held = Vec::new();
        loop {
            let before = held.len();
            for bytes in [64 << 20, 4 << 20, 256 << 10, 16 << 10] {
                while let Ok(taken) = r.admit_raster_working(bytes, crate::frame_demand::Allowance::Fresh) {
                    held.push(taken);
                }
                while let Ok((taken, _)) = r.admit_group(0, bytes, crate::frame_demand::Allowance::Fresh) {
                    held.push(taken);
                }
            }
            r.wait_idle().unwrap();
            if held.len() == before {
                break;
            }
        }
        let budget = r.factory.memory_budget().clone();
        r.publish_memory();
        budget.flush_reports();
        let snap = budget.snapshot();
        let device_id = snap.devices[0].device;
        let other = budget.register_owner(MemoryOwnerKind::Other, MemoryClass::Pinned, Some(device_id));
        let pin_gpu = snap.devices[0].limit_bytes;
        let pin_ram = snap.ram_limit_bytes;
        other.report(MemoryReport {
            gpu_bytes: pin_gpu,
            pinned_gpu_bytes: pin_gpu,
            ram_bytes: pin_ram,
            pinned_ram_bytes: pin_ram,
            ..Default::default()
        });
        budget.flush_reports();
        r.memory.invalidate_limits();
        r.refresh_memory_limits();
        (held, other)
    };

    let run_case = |cold: bool, pressed: bool| -> (BTreeMap<TileKey, Vec<u8>>, usize, u64) {
        let extent = [5120u32, 768];
        let zoom = 0.25f32;
        let mut doc = paint_document(extent, if offset_photo { "Photo" } else { "Paint" });
        let working = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(working);
        doc.working.target = Some(tid);
        if offset_photo {
            let image = rgba8_source([1280, 768], |x, y| {
                [((x * 3) % 251) as u8, ((y * 5) % 251) as u8, ((x + y) % 251) as u8, 255]
            });
            paint_mut(&mut doc).base = Some(PaintBase {
                image: image.into(),
                offset: [4096 - 17, 31],
                policy: Default::default(),
            });
        }
        let view_px = [(extent[0] as f32 * zoom) as u32, (extent[1] as f32 * zoom) as u32];
        let view = layer_render::ViewState {
            width_px: view_px[0],
            height_px: view_px[1],
            document_to_surface: [zoom, 0.0, 0.0, zoom, 0.0, 0.0],
        };
        let inv = ViewTransform { revision: 0, surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0] };
        let (mut input, consumer) = input_queue(128);
        let budget = MemoryBudget::with_facts(MemoryFacts {
            host_default_bytes: Some(512 << 20),
            override_bytes: Some(512 << 20),
            ..Default::default()
        });
        let facts = DeviceMemoryFacts { budget_bytes: Some(512 << 20), unified: true, ..Default::default() };
        let r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 40.0;
        brush.grain = None;

        let mut seq = 1u64;
        let mut ts = 10_000_000u64;
        let step = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
            engine.backend_mut().poll_startup().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            engine.render_frame_at(*ts).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            engine.backend_mut().wait_idle().unwrap();
            *ts += 10_000_000;
        };
        let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64, wait_display: bool| {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                step(engine, ts);
                let stroke_done = engine.backend().artwork_frame.is_some()
                    && !engine.has_active_stroke()
                    && !engine.has_pending_input()
                    && !engine.has_pending_document_edits()
                    && !engine.raster_backing_pending()
                    && !engine.backend().has_pending_submission()
                    && !engine.backend().stamp.merge_pending();
                if stroke_done && (!wait_display || engine.backend().next_frame() == layer_render::FrameDemand::Wait) {
                    return;
                }
                assert!(Instant::now() < deadline, "did not settle: {:?}", engine.backend().outstanding_terms());
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let push = |engine: &mut CanvasEngine<WgpuRasterizer>,
                    input: &mut layer_engine::InputProducer<PenEvent>,
                    seq: &mut u64,
                    ts: &mut u64,
                    xs: &[f32],
                    lift: bool| {
            for (i, &x) in xs.iter().enumerate() {
                let phase = if i == 0 {
                    PenPhase::Down
                } else if lift && i + 1 == xs.len() {
                    PenPhase::Up
                } else {
                    PenPhase::Move
                };
                input.push(PenEvent {
                    device_id: 1,
                    sequence: *seq,
                    timestamp_ns: *ts,
                    view_revision: 0,
                    phase,
                    tool: ToolKind::Pen,
                    surface_position: Point { x: x * zoom, y: 384.0 * zoom },
                    pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                    tilt_radians: [0.0; 2],
                    twist_radians: 0.0,
                    distance: 0.0,
                    flags: SampleFlags::PRIMARY,
                }).unwrap();
                *seq += 1;
                *ts += 10_000_000;
                while engine.has_pending_input() {
                    engine.render_frame_at(*ts).unwrap();
                    engine.backend_mut().wait_idle().unwrap();
                }
            }
        };

        settle(&mut engine, &mut ts, true);
        let across: Vec<f32> = (0..20).map(|i| 128.0 + i as f32 * 256.0).collect();
        if !offset_photo {
            brush.color_rgba_linear = [0.9, 0.15, 0.1, 1.0];
            engine.set_brush(brush.clone()).unwrap();
            push(&mut engine, &mut input, &mut seq, &mut ts, &across, true);
            settle(&mut engine, &mut ts, true);
            assert_eq!(engine.undo_len(), 1);
        }

        brush.color_rgba_linear = [0.1, 0.2, 0.95, 1.0];
        engine.set_brush(brush).unwrap();
        push(&mut engine, &mut input, &mut seq, &mut ts, &across, false);
        assert!(engine.backend().stamp.has_active());
        assert!(engine.backend().has_stamp_overlay(tid));
        assert!(engine.backend().stamp.active.as_ref().unwrap().finish_reserve.is_some());

        let forget = |engine: &mut CanvasEngine<WgpuRasterizer>, warm: u32| {
            engine.backend().source_tiles.borrow_mut().invalidate();
            if let Some(layer) = engine.backend_mut().paint_layers.iter_mut().find(|l| l.id == tid) {
                layer.pages.retain(|p| p.coordinate[0] < warm);
            }
        };
        if cold && !pressed { forget(&mut engine, 0); }
        input.push(PenEvent {
            device_id: 1,
            sequence: seq,
            timestamp_ns: ts,
            view_revision: 0,
            phase: PenPhase::Up,
            tool: ToolKind::Pen,
            surface_position: Point { x: *across.last().unwrap() * zoom, y: 384.0 * zoom },
            pressure: 0.0,
            tilt_radians: [0.0; 2],
            twist_radians: 0.0,
            distance: 0.0,
            flags: SampleFlags::PRIMARY,
        }).unwrap();
        ts += 10_000_000;
        let deadline = Instant::now() + Duration::from_secs(30);
        while engine.has_pending_input()
            || !engine.backend().stamp.merging.as_ref().is_some_and(|m| m.next_page > 0)
        {
            assert!(Instant::now() < deadline, "first piece never submitted");
            step(&mut engine, &mut ts);
        }
        let cursor = engine.backend().stamp.merging.as_ref().unwrap().next_page;
        let total = engine.backend().stamp.merging.as_ref().unwrap().pages.len();
        assert_eq!(cursor, 16, "the first piece must submit 16 pages");
        assert_eq!(total, 20);
        for offset in 0..4u32 {
            assert_eq!(engine.backend().stamp.merging.as_ref().unwrap().pages[cursor + offset as usize], [16 + offset, 1]);
        }

        let (pinned, before_totals) = if pressed {
            forget(&mut engine, 16);
            engine.backend_mut().memory.invalidate_limits();
            engine.backend_mut().refresh_memory_limits();
            let (held, other) = pin_both_pools(engine.backend_mut());
            assert!(!engine.backend().lane_exhausted(), "lane must not be exhausted before cold piece 2");
            let raster_before = engine.backend().raster_tiers.raster.used();
            let display_before = engine.backend().scene_tiers.display.used();
            let reserve_before = engine.backend().stamp.merging.as_ref().unwrap().source_reserve.bytes();
            (Some((held, other)), Some((raster_before.saturating_add(display_before), display_before, reserve_before)))
        } else {
            (None, None)
        };

        if let Some((combined_before, display_before, reserve_before)) = before_totals {
            let mut last_cursor = cursor;
            let mut first_cold_display = None;
            let mut cold_pages_observed = 0usize;
            let deadline = Instant::now() + Duration::from_secs(30);
            while engine.backend().stamp.merge_pending() || engine.backend().has_pending_submission() {
                assert!(Instant::now() < deadline, "pinned cold merge did not finish: {:?}", engine.backend().outstanding_terms());
                engine.backend_mut().wait_idle().unwrap();
                engine.backend_mut().poll_pending(view).unwrap();
                let _ = engine.poll_stamp_publication().unwrap();
                engine.backend_mut().wait_idle().unwrap();
                let now_cursor = engine.backend().stamp.merging.as_ref().map_or(total, |m| m.next_page);
                if now_cursor > last_cursor {
                    cold_pages_observed += 1;
                    last_cursor = now_cursor;
                    let raster_now = engine.backend().raster_tiers.raster.used();
                    let display_now = engine.backend().scene_tiers.display.used();
                    let baseline = *first_cold_display.get_or_insert(display_now);
                    assert!(
                        display_now <= baseline,
                        "offset_photo={offset_photo} cursor={now_cursor}: display grew across cold pages ({display_now} > {baseline})"
                    );
                    assert!(
                        display_now <= display_before.saturating_add(reserve_before),
                        "offset_photo={offset_photo} cursor={now_cursor}: display overdraft exceeded reserve ({display_now} > {display_before} + {reserve_before})"
                    );
                    assert!(
                        raster_now.saturating_add(display_now) <= combined_before,
                        "offset_photo={offset_photo} cursor={now_cursor}: combined raster+display grew ({raster_now} + {display_now} > {combined_before})"
                    );
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            assert!(cold_pages_observed >= 3, "offset_photo={offset_photo}: expected >= 3 cold pages, observed {cold_pages_observed}");
        } else if cold {
            forget(&mut engine, 16);
            let r = engine.backend_mut();
            let space = r.device.working_space();
            r.moving_decode = None;
            r.source_results.clear();
            let first_piece = r.stamp.merging.as_ref().unwrap().consumed.iter().flat_map(|batch| &batch.tiles)
                .map(|tile| (tile.view.clone(), tile.created)).collect::<Vec<_>>();
            let still_read = first_piece.iter().filter_map(|(view, _)| r.source_tiles.borrow().lease(view)).collect::<Vec<_>>();
            assert!(!still_read.is_empty(), "offset_photo={offset_photo}: the first piece decoded no page of its own");
            r.reclaim_stamp_sources(true);
            assert!(!r.stamp.merging.as_ref().unwrap().consumed.is_empty(), "offset_photo={offset_photo}: the finish forgets pages that a reader still holds");
            drop(still_read);
            let unasked = crate::object_image_mips::PreparedImageWork::Coordinates { destination: std::sync::Weak::new(), pixels: Err(String::new()) };
            let whole_queue = r.image_decode_queue(space).unwrap().fill();
            r.source_results.push_back((space, unasked, whole_queue));
            let deadline = Instant::now() + Duration::from_secs(30);
            while engine.backend().stamp.merge_pending() {
                assert!(Instant::now() < deadline, "cold merge did not finish: {:?}", engine.backend().outstanding_terms());
                engine.backend_mut().wait_idle().unwrap();
                engine.backend_mut().poll_pending(view).unwrap();
                let _ = engine.poll_stamp_publication().unwrap();
            }
            assert!(
                !engine.backend().source_results.iter().any(|(_, work, _)| matches!(work, crate::object_image_mips::PreparedImageWork::Coordinates { .. })),
                "a finish whose decodes find the queue full picks up results nothing waits for"
            );
            let kept = first_piece.iter().filter(|(view, created)| engine.backend().source_tiles.borrow().consumed_tile(view)
                .is_some_and(|tile| tile.created == *created)).count();
            assert_eq!(kept, 0, "offset_photo={offset_photo}: the finish keeps pages of its first piece");
        }
        settle(&mut engine, &mut ts, false);
        let refusals = engine.metrics().stroke_memory_refusals;
        let failures = engine.take_stamp_failures();
        drop(pinned);
        engine.backend().factory.memory_budget().flush_reports();
        engine.backend_mut().memory.invalidate_limits();
        engine.backend_mut().refresh_memory_limits();
        settle(&mut engine, &mut ts, true);
        assert!(failures.is_empty(), "offset_photo={offset_photo} pressed={pressed}: unexpected stamp failures {failures:?}");

        let rev = engine.document().target_raster(tid).unwrap().clone();
        let tiles = rev
            .wait_data()
            .unwrap()
            .tiles
            .iter()
            .filter(|(k, _)| k.plane == layer_core::raster::RasterPlane::Color)
            .map(|(k, t)| (*k, t.wait_backing().unwrap().decode_on_worker().unwrap().to_vec()))
            .collect();
        let undo_after = engine.undo_len();
        if pressed {
            assert!(engine.undo().unwrap(), "offset_photo={offset_photo}: finished stroke must undo in one step");
            settle(&mut engine, &mut ts, true);
            assert_eq!(engine.undo_len(), undo_after - 1);
        }
        (tiles, undo_after, refusals)
    };

    let (expected_tiles, expected_u, expected_refusals) = run_case(false, false);
    assert_eq!(expected_refusals, 0);
    assert_eq!(expected_u, expected_undo);
    let (actual_tiles, actual_u, actual_refusals) = run_case(true, true);
    assert_eq!(actual_refusals, 0, "offset_photo={offset_photo}: painted stamp stroke must not be refused at cursor 16");
    assert_eq!(actual_u, expected_undo, "offset_photo={offset_photo}: stroke must be saved as one Undo step");
    assert_eq!(actual_tiles, expected_tiles, "offset_photo={offset_photo}: saved tiles must match ample-room run");
    let (roomy_tiles, ..) = run_case(true, false);
    assert_eq!(roomy_tiles, expected_tiles, "offset_photo={offset_photo}: saved tiles must match when cold pages have room");
}

#[test]
fn stamp_stroke_finishes_over_cold_stored_paint_when_lane_is_pinned() {
    assert_stamp_stroke_finishes_over_cold_base_when_lane_is_pinned(false, 2);
}

#[test]
fn stamp_stroke_finishes_over_cold_offset_photo_when_lane_is_pinned() {
    assert_stamp_stroke_finishes_over_cold_base_when_lane_is_pinned(true, 1);
}

#[test]
fn stamp_source_reserve_bytes_counts_real_formats_and_curves() {
    use layer_core::authored::PaintBase;
    use layer_core::color::{ColorProfile, DocumentColor, RgbSpace, SampleDepth};
    use layer_core::color::source::{SourceChannels, SourceImage, SourceInterpretation, rgba8_source};

    let kib = 1024u64;
    let display = Arc::new(crate::residency::Tier::default());
    let cache = crate::scene::sources::DecodedTiles::within(&display, RgbSpace::Srgb);
    let srgb = |depth| DocumentColor { space: RgbSpace::Srgb, depth };

    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::U8), false, None), (1024 + 256 + 512) * kib);
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::U16), false, None), (1024 + 512 + 512) * kib);
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::F16), false, None), (1024 + 512 + 512) * kib);
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::F32), false, None), (1024 + 1024 + 512) * kib);
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::U8), true, None), (1024 + 64 + 512) * kib);
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::F32), true, None), (1024 + 512 + 512) * kib);

    let aligned = PaintBase::new(rgba8_source([512, 512], |_, _| [10, 20, 30, 255]).into());
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::U8), false, Some(&aligned)), (1024 + 256 + 512) * kib);

    let offset_one_axis = PaintBase { offset: [17, 0], ..aligned.clone() };
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::U8), false, Some(&offset_one_axis)), (3072 + 256 + 512) * kib);

    let offset_u8 = PaintBase { offset: [17, 31], ..aligned.clone() };
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::U8), false, Some(&offset_u8)), (5120 + 256 + 512) * kib);
    assert_eq!(cache.stamp_source_reserve_bytes(srgb(SampleDepth::F32), false, Some(&offset_u8)), (5120 + 1024 + 256 + 512) * kib);

    let adobe_u16 = Arc::new(SourceImage {
        extent: [256, 256],
        resolution: None,
        interpretation: SourceInterpretation {
            profile: ColorProfile::Builtin(RgbSpace::AdobeRgb),
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U16,
            profile_assumed: false,
        },
        tiles: Default::default(),
    });
    let offset_adobe = PaintBase { image: adobe_u16.into(), offset: [17, 31], policy: Default::default() };
    assert_eq!(
        cache.stamp_source_reserve_bytes(srgb(SampleDepth::U8), false, Some(&offset_adobe)),
        (5120 + 256 + 512 + 512 + 512) * kib
    );
    let cmyk = Arc::new(SourceImage {
        extent: [256, 256],
        resolution: None,
        interpretation: SourceInterpretation {
            profile: ColorProfile::Builtin(RgbSpace::Srgb),
            channels: SourceChannels::Cmyk,
            depth: SampleDepth::U8,
            profile_assumed: false,
        },
        tiles: Default::default(),
    });
    let offset_cmyk = PaintBase { image: cmyk.into(), offset: [17, 31], policy: Default::default() };
    assert_eq!(
        cache.stamp_source_reserve_bytes(srgb(SampleDepth::U8), false, Some(&offset_cmyk)),
        (5120 + 256 + 512) * kib
    );
}

#[test]
fn crossing_stamp_stroke_keeps_display_current_during_finish() {
    use crate::layer_tests::placement::{paint_document, target};
    use layer_core::{
        DefaultBrushPreset, DeviceMemoryFacts, MemoryBudget, MemoryFacts, Point, default_brush,
    };
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind, ViewTransform, input_queue,
    };
    use layer_render::CanvasRenderer;
    use std::time::{Duration, Instant};

    type Tiles = std::collections::BTreeMap<layer_core::raster::TileKey, Vec<u8>>;
    let run = |overlap_red: bool, switch_mid_page: bool| -> (Tiles, usize, usize, usize, u64, usize, Vec<[f32; 4]>) {
        let extent = [8_192u32, 8_192];
        let zoom = 1024.0 / 8_192.0;
        let mut doc = paint_document(extent, "Crossing8k");
        let working = doc.scene().order()[0];
        let tid = target(&doc);
        doc.working.occurrence = Some(working);
        doc.working.target = Some(tid);
        let view = layer_render::ViewState {
            width_px: 1024,
            height_px: 1024,
            document_to_surface: [zoom, 0.0, 0.0, zoom, 0.0, 0.0],
        };
        let inv = ViewTransform { revision: 0, surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0] };
        let (mut input, consumer) = input_queue(512);
        let budget = MemoryBudget::with_facts(MemoryFacts {
            total_bytes: Some(4 << 30),
            available_bytes: Some(2 << 30),
            override_bytes: Some(if overlap_red { 1024 << 20 } else { 4 << 30 }),
            ..Default::default()
        });
        let facts = DeviceMemoryFacts {
            budget_bytes: Some(if overlap_red { 1536 << 20 } else { 4 << 30 }),
            unified: true,
            ..Default::default()
        };
        let r = crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget).unwrap();
        let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();

        let mut seq = 1u64;
        let mut ts = 10_000_000u64;
        let push_point = |input: &mut layer_engine::InputProducer<PenEvent>,
                          seq: &mut u64,
                          ts: &mut u64,
                          phase: PenPhase,
                          x: f32,
                          y: f32| {
            input.push(PenEvent {
                device_id: 1,
                sequence: *seq,
                timestamp_ns: *ts,
                view_revision: 0,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point { x: x * zoom, y: y * zoom },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            }).unwrap();
            *seq += 1;
            *ts += 16_000_000;
        };

        let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                engine.backend_mut().poll_startup().unwrap();
                engine.render_frame_at(*ts).unwrap();
                let _ = engine.poll_stamp_publication().unwrap();
                *ts += 16_000_000;
                if engine.backend().artwork_frame.is_some()
                    && !engine.has_active_stroke()
                    && !engine.has_pending_input()
                    && !engine.has_pending_document_edits()
                    && !engine.raster_backing_pending()
                    && !engine.backend().has_pending_submission()
                    && !engine.backend().stamp.merge_pending()
                    && engine.backend().next_frame() == layer_render::FrameDemand::Wait
                {
                    break;
                }
                assert!(Instant::now() < deadline, "canvas did not settle");
                std::thread::sleep(Duration::from_millis(1));
            }
            engine.backend_mut().wait_idle().unwrap();
        };

        settle(&mut engine, &mut ts);

        let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
        brush.diameter = 2000.0;
        brush.stabilization.strength = 0.0;
        brush.taper.mode = layer_core::TaperMode::Off;
        brush.color_rgba_linear = [0.75, 0.2, 0.15, 1.0];
        engine.set_brush(brush.clone()).unwrap();

        let red_pts: &[(f32, f32)] = &[
            (1250.0, 1100.0), (1250.0, 3000.0), (1250.0, 5000.0), (1250.0, 7000.0),
            (3000.0, 7000.0), (3000.0, 5000.0), (3000.0, 3000.0), (3000.0, 1100.0),
            (4600.0, 1100.0), (4600.0, 3000.0), (4600.0, 5000.0), (4600.0, 7000.0),
        ];
        for (i, &(x, y)) in red_pts.iter().enumerate() {
            push_point(&mut input, &mut seq, &mut ts, if i == 0 { PenPhase::Down } else { PenPhase::Move }, x, y);
            while engine.has_pending_input() {
                engine.render_frame_at(ts).unwrap();
                let _ = engine.poll_stamp_publication().unwrap();
                engine.backend_mut().wait_idle().unwrap();
                ts += 16_000_000;
            }
        }
        let red_id = engine.backend().stamp.active.as_ref().unwrap().stroke_id;
        let hold_red = overlap_red.then(|| engine.backend().prioritize_raster_presentation());
        push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 4600.0, 7000.0);
        while engine.has_pending_input() {
            engine.render_frame_at(ts).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            ts += 16_000_000;
        }
        if !overlap_red {
            settle(&mut engine, &mut ts);
        }

        brush.color_rgba_linear = [0.12, 0.25, 0.85, 1.0];
        engine.set_brush(brush).unwrap();
        let blue_pts: &[(f32, f32)] = &[
            (2750.0, 1250.0), (4500.0, 1250.0), (6600.0, 1250.0),
            (6600.0, 3750.0), (4500.0, 3750.0), (2750.0, 3750.0),
            (2750.0, 6400.0), (4500.0, 6400.0), (6600.0, 6400.0),
        ];
        for (i, &(x, y)) in blue_pts.iter().enumerate() {
            push_point(&mut input, &mut seq, &mut ts, if i == 0 { PenPhase::Down } else { PenPhase::Move }, x, y);
        }
        push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 6600.0, 6400.0);
        drop(hold_red);

        let mut blue_merging_seen = false;
        let mut hold_blue = None;
        let mut hold_blue_since: Option<Instant> = None;
        let mut initial_current = None;
        let mut total_cells = 0usize;
        let mut max_current_during_merge = 0usize;
        let mut composited_during_merge = 0u64;
        let mut subs_after_current = 0usize;
        let (mut started_a_page, mut switched_mid_page) = (false, false);
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            assert!(Instant::now() < deadline, "crossing strokes did not settle");
            let r = engine.backend();
            let merging_blue_before = r.stamp.merging.as_ref().is_some_and(|m| m.stroke.stroke_id != red_id);
            let idle_display_before = merging_blue_before
                && !r.stamp.display_dirty()
                && r.scale_display.as_ref().is_some_and(|cache| {
                    let shown = cache.shown_cells();
                    !shown.is_empty() && shown.iter().all(|(_, s)| s.is_some())
                });
            let subs_before = r.metrics.submissions;
            let composited_before = r.metrics.composited_pixels;
            let queued_before = r.scale_display.as_ref().unwrap().queued_page_steps();
            if switch_mid_page && merging_blue_before {
                engine.backend_mut().frame_pace.pin(0., [crate::scene::PASS_TAPS; 2]);
                if started_a_page {
                    engine.backend_mut().expedite_pending_merge();
                }
            }
            engine.render_frame_at(ts).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            ts += 16_000_000;
            let r = engine.backend();
            let merging_blue = r.stamp.merging.as_ref().is_some_and(|m| m.stroke.stroke_id != red_id);
            if switch_mid_page && merging_blue && !started_a_page {
                started_a_page = r.scale_display.as_ref().unwrap().queued_page_steps().iter()
                    .any(|(page, &steps)| steps > 0 && queued_before.get(page).is_some_and(|&before| steps < before));
                if started_a_page {
                    hold_blue = None;
                }
            }
            if merging_blue_before && !merging_blue {
                switched_mid_page = queued_before.values().any(|&steps| steps > 0);
            }
            if merging_blue {
                let shown = r.scale_display.as_ref().unwrap().shown_cells();
                total_cells = shown.len();
                let current = shown.iter().filter(|(_, s)| s.is_some()).count();
                if !blue_merging_seen {
                    blue_merging_seen = true;
                    initial_current = Some(current);
                    if overlap_red {
                        hold_blue = Some(r.prioritize_raster_presentation());
                        hold_blue_since = Some(Instant::now());
                    }
                } else {
                    let delta = (r.metrics.submissions - subs_before) as usize;
                    if merging_blue_before && delta > 0 {
                        composited_during_merge += r.metrics.composited_pixels - composited_before;
                        if idle_display_before {
                            subs_after_current += delta;
                        }
                    }
                    max_current_during_merge = max_current_during_merge.max(current);
                    if hold_blue.is_some()
                        && (current == total_cells
                            || hold_blue_since.is_some_and(|t| t.elapsed() >= Duration::from_secs(15)))
                    {
                        hold_blue = None;
                    }
                }
            } else {
                hold_blue = None;
            }
            let settled = !engine.has_active_stroke()
                && !engine.has_pending_input()
                && !engine.has_pending_document_edits()
                && !engine.raster_backing_pending()
                && !r.has_pending_submission()
                && !r.stamp.merge_pending()
                && r.next_frame() == layer_render::FrameDemand::Wait;
            if settled && (blue_merging_seen || !overlap_red) {
                assert!(switched_mid_page || !switch_mid_page, "the stroke must join its layer while a page is half drawn");
                let shown = r.scale_display.as_ref().unwrap().shown_cells();
                assert!(
                    !shown.is_empty() && shown.iter().all(|(_, s)| s.is_some()),
                    "all display cells must be current after finish settles"
                );
                break;
            }
            if !r.settling_ready() {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert!(engine.take_stamp_failures().is_empty());
        let mut picture = crate::scene::scale::tests::display_pixels(engine.backend());
        picture.extend(navigator_pixels(engine.backend()).1);
        let rev = engine.document().target_raster(tid).unwrap().clone();
        let tiles = rev
            .wait_data()
            .unwrap()
            .tiles
            .iter()
            .filter(|(k, _)| k.plane == layer_core::raster::RasterPlane::Color)
            .map(|(k, t)| (*k, t.wait_backing().unwrap().decode_on_worker().unwrap().to_vec()))
            .collect();
        (tiles, initial_current.unwrap_or(0), max_current_during_merge, total_cells, composited_during_merge, subs_after_current, picture)
    };

    let (expected_tiles, .., expected_picture) = run(false, false);
    let assert_shown = |picture: Vec<[f32; 4]>, when: &str| {
        assert_eq!(picture.len(), expected_picture.len());
        let off = picture.iter().zip(&expected_picture).filter(|(a, b)| a.iter().zip(b.iter()).any(|(a, b)| (a - b).abs() > 0.02)).count();
        assert_eq!(off, 0, "canvas and navigator must show the finished stroke {when}");
    };
    let (tiles, .., picture) = run(true, true);
    assert_eq!(tiles, expected_tiles, "final saved pixels must match reference after a switch mid-page");
    assert_shown(picture, "when it joins its layer while a page is half drawn");
    let (actual_tiles, initial_current, max_current_during_merge, total_cells, composited_during_merge, subs_after_current, picture) = run(true, false);
    assert_shown(picture, "after an ordinary finish");
    assert!(total_cells > 0);
    assert!(
        initial_current < total_cells,
        "test must start blue merge with queued display cells ({initial_current}/{total_cells})"
    );
    assert_eq!(
        max_current_during_merge, total_cells,
        "all display cells must become current during blue's merge ({max_current_during_merge}/{total_cells}, initial={initial_current})"
    );
    assert_eq!(
        subs_after_current, 0,
        "no display submission may run once all display cells are current ({subs_after_current})"
    );
    assert!(
        composited_during_merge <= 2 * total_cells as u64 * u64::from(PAGE_SIZE).pow(2),
        "each display cell is composited at most once per crossing stroke during the merge ({composited_during_merge} px for {total_cells} cells)"
    );
    assert_eq!(actual_tiles, expected_tiles, "final saved pixels must match reference");
}

fn setup_two_layer_crossing_stroke() -> (
    layer_engine::CanvasEngine<WgpuRasterizer>,
    layer_engine::InputProducer<layer_engine::PenEvent>,
    SourceTarget,
    u64,
    u64,
    u64,
) {
    use layer_core::{
        DefaultBrushPreset, DeviceMemoryFacts, MemoryBudget, MemoryFacts, Point, default_brush,
    };
    use layer_engine::{
        CanvasEngine, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
        ViewTransform, input_queue,
    };
    use layer_render::CanvasRenderer;
    use std::time::{Duration, Instant};

    let extent = [8_192u32, 8_192];
    let zoom = 1024.0 / 8_192.0;
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let (layer1, tid1) = crate::test_support::add_paint(&mut artwork, "Layer 1", extent);
    let (layer2, tid2) = crate::test_support::add_paint(&mut artwork, "Layer 2", extent);
    artwork.occurrences.get_mut(layer1).unwrap().blend = layer_core::LayerBlend::Multiply;
    artwork.occurrences.get_mut(layer2).unwrap().blend = layer_core::LayerBlend::Multiply;
    let mut doc = layer_core::Document::from_artwork(artwork).unwrap();
    assert!(
        doc.scene().order().iter().position(|&h| h == layer1)
            < doc.scene().order().iter().position(|&h| h == layer2)
    );
    doc.working.occurrence = Some(layer1);
    doc.working.target = Some(tid1);

    let view = layer_render::ViewState {
        width_px: 1024,
        height_px: 1024,
        document_to_surface: [zoom, 0.0, 0.0, zoom, 0.0, 0.0],
    };
    let inv = ViewTransform {
        revision: 0,
        surface_to_document: [1.0 / zoom, 0.0, 0.0, 1.0 / zoom, 0.0, 0.0],
    };
    let (mut input, consumer) = input_queue(512);
    let budget = MemoryBudget::with_facts(MemoryFacts {
        total_bytes: Some(4 << 30),
        available_bytes: Some(2 << 30),
        override_bytes: Some(1024 << 20),
        ..Default::default()
    });
    let facts = DeviceMemoryFacts {
        budget_bytes: Some(1536 << 20),
        unified: true,
        ..Default::default()
    };
    let r =
        crate::memory::memory_tests::renderer_in_budget(doc.composition().color, facts, budget)
            .unwrap();
    let mut engine = CanvasEngine::new(r, doc, consumer, view, inv).unwrap();
    engine
        .set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() })
        .unwrap();

    let mut seq = 1u64;
    let mut ts = 10_000_000u64;
    let push_point = |input: &mut layer_engine::InputProducer<PenEvent>,
                      seq: &mut u64,
                      ts: &mut u64,
                      phase: PenPhase,
                      x: f32,
                      y: f32| {
        input
            .push(PenEvent {
                device_id: 1,
                sequence: *seq,
                timestamp_ns: *ts,
                view_revision: 0,
                phase,
                tool: ToolKind::Pen,
                surface_position: Point { x: x * zoom, y: y * zoom },
                pressure: if phase == PenPhase::Up { 0.0 } else { 1.0 },
                tilt_radians: [0.0; 2],
                twist_radians: 0.0,
                distance: 0.0,
                flags: SampleFlags::PRIMARY,
            })
            .unwrap();
        *seq += 1;
        *ts += 16_000_000;
    };

    let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, ts: &mut u64| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            engine.backend_mut().poll_startup().unwrap();
            engine.render_frame_at(*ts).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            *ts += 16_000_000;
            if engine.backend().artwork_frame.is_some()
                && !engine.has_active_stroke()
                && !engine.has_pending_input()
                && !engine.has_pending_document_edits()
                && !engine.raster_backing_pending()
                && !engine.backend().has_pending_submission()
                && !engine.backend().stamp.merge_pending()
                && engine.backend().next_frame() == layer_render::FrameDemand::Wait
            {
                break;
            }
            assert!(Instant::now() < deadline, "canvas did not settle");
            std::thread::sleep(Duration::from_millis(1));
        }
        engine.backend_mut().wait_idle().unwrap();
    };

    settle(&mut engine, &mut ts);

    let mut brush = default_brush(DefaultBrushPreset::Paintbrush);
    brush.diameter = 2000.0;
    brush.stabilization.strength = 0.0;
    brush.taper.mode = layer_core::TaperMode::Off;
    brush.color_rgba_linear = [0.75, 0.2, 0.15, 1.0];
    engine.set_brush(brush.clone()).unwrap();

    let red_pts: &[(f32, f32)] = &[
        (1250.0, 1100.0), (1250.0, 3000.0), (1250.0, 5000.0), (1250.0, 7000.0),
        (3000.0, 7000.0), (3000.0, 5000.0), (3000.0, 3000.0), (3000.0, 1100.0),
        (4600.0, 1100.0), (4600.0, 3000.0), (4600.0, 5000.0), (4600.0, 7000.0),
    ];
    for (i, &(x, y)) in red_pts.iter().enumerate() {
        push_point(
            &mut input,
            &mut seq,
            &mut ts,
            if i == 0 { PenPhase::Down } else { PenPhase::Move },
            x,
            y,
        );
    }
    push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 4600.0, 7000.0);
    settle(&mut engine, &mut ts);

    let red_tiles = engine
        .document()
        .target_raster(tid1)
        .unwrap()
        .wait_data()
        .unwrap()
        .tiles
        .keys()
        .filter(|k| k.plane == layer_core::raster::RasterPlane::Color)
        .count() as u64;
    assert!(red_tiles > 0);

    engine.set_active_layer(layer2).unwrap();
    brush.color_rgba_linear = [0.12, 0.25, 0.85, 1.0];
    engine.set_brush(brush).unwrap();
    {
        let r = engine.backend_mut();
        r.source_tiles.borrow_mut().invalidate();
        r.source_results.clear();
        r.moving_decode = None;
        r.device.source_samples.trim_to(0);
        if let Some(layer) = r.paint_layers.iter_mut().find(|l| l.id == tid1) {
            layer.pages.clear();
        }
        r.scene = None;
        r.scale_display = None;
    }
    let misses_before_blue = engine.backend().metrics().source_tile_misses;

    let blue_pts: &[(f32, f32)] = &[
        (2750.0, 1250.0), (4500.0, 1250.0), (6600.0, 1250.0),
        (6600.0, 3750.0), (4500.0, 3750.0), (2750.0, 3750.0),
        (2750.0, 6400.0), (4500.0, 6400.0), (6600.0, 6400.0),
    ];
    for (i, &(x, y)) in blue_pts.iter().enumerate() {
        push_point(
            &mut input,
            &mut seq,
            &mut ts,
            if i == 0 { PenPhase::Down } else { PenPhase::Move },
            x,
            y,
        );
    }
    push_point(&mut input, &mut seq, &mut ts, PenPhase::Up, 6600.0, 6400.0);
    (engine, input, tid2, ts, red_tiles, misses_before_blue)
}

#[test]
fn crossing_stamp_stroke_over_second_layer_does_not_starve_finish() {
    use layer_render::CanvasRenderer;
    use std::time::{Duration, Instant};

    let (mut engine, _input, tid2, mut ts, ..) = setup_two_layer_crossing_stroke();
    let mut merge_steps = 0usize;
    let mut starved_ready_merges = 0usize;
    let mut saw_merge = false;
    let mut initial_current = None;
    let mut max_current_during_merge = 0usize;
    let mut total_cells = 0usize;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < deadline, "two-layer crossing stroke did not settle");
        let r = engine.backend();
        let next_before = r.stamp.merging.as_ref().map(|m| m.next_page);
        let ready_before = r.settling_ready();
        let subs_before = r.metrics.submissions;
        engine.render_frame_at(ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        ts += 16_000_000;
        let r = engine.backend();
        let next_after = r.stamp.merging.as_ref().map(|m| m.next_page);
        let subs_after = r.metrics.submissions;
        if let Some(after) = next_after {
            let shown = r.scale_display.as_ref().unwrap().shown_cells();
            total_cells = shown.len();
            let current = shown.iter().filter(|(_, s)| s.is_some()).count();
            if !saw_merge {
                saw_merge = true;
                initial_current = Some(current);
            } else if let Some(before) = next_before {
                max_current_during_merge = max_current_during_merge.max(current);
                if after > before {
                    merge_steps += 1;
                } else if ready_before && subs_after > subs_before {
                    starved_ready_merges += 1;
                }
            }
        }
        let settled = !engine.has_active_stroke()
            && !engine.has_pending_input()
            && !engine.has_pending_document_edits()
            && !engine.raster_backing_pending()
            && !r.has_pending_submission()
            && !r.stamp.merge_pending()
            && r.next_frame() == layer_render::FrameDemand::Wait;
        if settled && saw_merge {
            let shown = r.scale_display.as_ref().unwrap().shown_cells();
            assert!(
                !shown.is_empty() && shown.iter().all(|(_, s)| s.is_some()),
                "all display cells must be current after finish settles"
            );
            break;
        }
        if !r.settling_ready() {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    assert!(engine.take_stamp_failures().is_empty());
    assert!(merge_steps > 0, "second layer stroke must finish through multi-step merge");
    let initial_current = initial_current.unwrap_or(total_cells);
    assert!(
        total_cells > 0 && initial_current < total_cells,
        "second layer merge must start with queued display cells ({initial_current}/{total_cells}, merge_steps={merge_steps})"
    );
    assert_eq!(
        starved_ready_merges, 0,
        "no display redraw may skip a ready merge step (starved={starved_ready_merges}, merge_steps={merge_steps})"
    );
    assert!(
        max_current_during_merge > initial_current,
        "more display cells must become current during the finish ({initial_current} -> {max_current_during_merge}/{total_cells}, merge_steps={merge_steps})"
    );
    let rev2 = engine.document().target_raster(tid2).unwrap().clone();
    assert!(!rev2.wait_data().unwrap().tiles.is_empty());
}

#[test]
fn crossing_stamp_stroke_finishes_display_before_merging() {
    use crate::frame_demand::{
        Input,
        Outstanding::{Blocked, Runnable},
    };
    use layer_render::CanvasRenderer;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let (mut engine, _input, tid2, mut ts, red_tiles, misses_before_blue) =
        setup_two_layer_crossing_stroke();
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let wake_tx = std::sync::Mutex::new(wake_tx);
    engine.backend_mut().set_preparation_wake(Arc::new(move || {
        let _ = wake_tx.lock().unwrap().send(());
    }));
    let mut saw_merge = false;
    let mut initial_current = None;
    let mut total_cells = 0usize;
    let mut merge_steps = 0usize;
    let mut merge_while_display_owed = 0usize;
    let mut interleaved_turns = 0usize;
    let mut display_subs_during_merge_phase = 0usize;
    let mut merge_started = false;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        assert!(Instant::now() < deadline, "crossing stroke did not settle");
        let _ = engine.poll_stamp_publication().unwrap();
        if !engine.has_pending_input() && engine.backend().next_frame() == layer_render::FrameDemand::Wait {
            let r = engine.backend();
            let settled = !engine.has_active_stroke()
                && !engine.has_pending_document_edits()
                && !engine.raster_backing_pending()
                && !r.has_pending_submission()
                && !r.stamp.merge_pending();
            if settled && saw_merge {
                let shown = r.scale_display.as_ref().unwrap().shown_cells();
                assert!(
                    !shown.is_empty() && shown.iter().all(|(_, s)| s.is_some()),
                    "all display cells must be current after finish settles"
                );
                break;
            }
            wake_rx
                .recv_timeout(Duration::from_secs(15))
                .unwrap_or_else(|_| {
                    let r = engine.backend();
                    panic!(
                        "crossing stroke renderer must wake without forced polls (saw_merge={saw_merge}, active={}, edits={}, backing={}, pending_sub={}, merge={}, display={:?}, merge_wait={:?}, terms={:?})",
                        engine.has_active_stroke(),
                        engine.has_pending_document_edits(),
                        engine.raster_backing_pending(),
                        r.has_pending_submission(),
                        r.stamp.merge_pending(),
                        r.stamp_display_demand(),
                        r.stamp_merge_wait(),
                        r.outstanding_terms(),
                    );
                });
            continue;
        }
        let r = engine.backend();
        let next_before = r.stamp.merging.as_ref().map(|m| m.next_page);
        let display_owed_before = next_before.is_some()
            && r.scale_display
                .as_ref()
                .and_then(|cache| cache.queued_cells_demand(r))
                .is_some_and(|demand| {
                    matches!(demand, Runnable | Blocked(Input::Gpu | Input::Decode | Input::Compile))
                });
        let subs_before = r.metrics.submissions;
        engine.render_frame_at(ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        ts += 16_000_000;
        let r = engine.backend();
        let next_after = r.stamp.merging.as_ref().map(|m| m.next_page);
        let subs_after = r.metrics.submissions;
        if let Some(after) = next_after {
            let shown = r.scale_display.as_ref().unwrap().shown_cells();
            total_cells = shown.len();
            let current = shown.iter().filter(|(_, s)| s.is_some()).count();
            if !saw_merge {
                saw_merge = true;
                initial_current = Some(current);
            } else if let Some(before) = next_before {
                let merged = after > before;
                let displayed = subs_after > subs_before;
                if merged {
                    merge_steps += 1;
                    merge_started = true;
                    if display_owed_before {
                        merge_while_display_owed += 1;
                    }
                    if displayed {
                        interleaved_turns += 1;
                    }
                } else if merge_started && displayed {
                    display_subs_during_merge_phase += 1;
                }
            }
        } else if next_before.is_some() {
            merge_steps += 1;
            merge_started = true;
            if display_owed_before {
                merge_while_display_owed += 1;
            }
            if r.has_pending_submission() && subs_after > subs_before {
                interleaved_turns += 1;
            }
        }
    }

    let display_misses = engine.backend().metrics().source_tile_misses - misses_before_blue;
    assert!(engine.take_stamp_failures().is_empty());
    assert!(merge_steps > 0, "crossing stroke must finish through multi-step merge");
    let initial_current = initial_current.unwrap_or(total_cells);
    assert!(
        total_cells > 0 && initial_current < total_cells,
        "merge must start with queued display cells ({initial_current}/{total_cells}, merge_steps={merge_steps})"
    );
    assert_eq!(
        merge_while_display_owed, 0,
        "no merge step may run while visible cells owe display work (merge_while_display_owed={merge_while_display_owed}, interleaved={interleaved_turns}, merge_steps={merge_steps})"
    );
    assert_eq!(
        interleaved_turns, 0,
        "no turn may run both a merge step and a display redraw (interleaved={interleaved_turns}, merge_steps={merge_steps})"
    );
    assert_eq!(
        display_subs_during_merge_phase, 0,
        "no display redraw may run after merging begins (display_subs={display_subs_during_merge_phase}, merge_steps={merge_steps})"
    );
    assert!(
        display_misses <= red_tiles,
        "red layer tiles must be read at most once for the display (misses={display_misses}, red_tiles={red_tiles})"
    );
    let rev2 = engine.document().target_raster(tid2).unwrap().clone();
    assert!(!rev2.wait_data().unwrap().tiles.is_empty());
}

#[test]
fn crossing_stamp_stroke_draws_moving_view_before_merging_and_merges_when_current() {
    use layer_engine::{CanvasEngine, ViewTransform};
    use layer_render::CanvasRenderer;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let (mut engine, _input, tid2, mut ts, ..) = setup_two_layer_crossing_stroke();
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let wake_tx = std::sync::Mutex::new(wake_tx);
    engine.backend_mut().set_preparation_wake(Arc::new(move || {
        let _ = wake_tx.lock().unwrap().send(());
    }));

    let zoom_view = |origin_x: f32, origin_y: f32, rev: u64| {
        (
            layer_render::ViewState {
                width_px: 1024,
                height_px: 1024,
                document_to_surface: [1.0, 0.0, 0.0, 1.0, -origin_x, -origin_y],
            },
            ViewTransform {
                revision: rev,
                surface_to_document: [1.0, 0.0, 0.0, 1.0, origin_x, origin_y],
            },
        )
    };

    let visible_cells = |cache: &crate::scene::scale::Cache, left: u32| -> Vec<Option<bool>> {
        cache.shown_cells().into_iter()
            .filter(|([x, y], _)| (left / PAGE_SIZE..(left + 1024).div_ceil(PAGE_SIZE)).contains(x) && (3648 / PAGE_SIZE..(3648u32 + 1024).div_ceil(PAGE_SIZE)).contains(y))
            .map(|(_, shown)| shown).collect()
    };
    let wait_for_demand = |engine: &CanvasEngine<WgpuRasterizer>, wake_rx: &mpsc::Receiver<()>| {
        while engine.backend().next_frame() == layer_render::FrameDemand::Wait {
            wake_rx
                .recv_timeout(Duration::from_secs(15))
                .expect("renderer must wake after view change or GPU work");
        }
    };

    let deadline = Instant::now() + Duration::from_secs(60);
    while engine.backend().stamp.merging.is_none() {
        assert!(Instant::now() < deadline, "blue stroke never entered merge");
        engine.render_frame_at(ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        ts += 16_000_000;
        if engine.backend().stamp.merging.is_none() {
            wait_for_demand(&engine, &wake_rx);
        }
    }

    let mut view_rev = 1u64;
    let mut moving_owed_merge_steps = 0usize;
    let mut moving_display_subs = 0usize;
    for step in 0..5usize {
        engine.backend_mut().wait_idle().unwrap();
        let (view, inv) = zoom_view(1024.0 + step as f32 * 512.0, 1536.0, view_rev);
        view_rev += 1;
        engine.set_view(view, inv);
        let r = engine.backend();
        assert!(
            r.presentation_page(Some(view)).is_some(),
            "viewport must keep a presentable picture while moving during finish"
        );
        let next_before = r.stamp.merging.as_ref().map(|m| m.next_page);
        let subs_before = r.metrics.submissions;
        engine.render_frame_at(ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        ts += 16_000_000;
        let r = engine.backend();
        if let (Some(before), Some(after)) = (next_before, r.stamp.merging.as_ref().map(|m| m.next_page)) {
            if after > before {
                moving_owed_merge_steps += 1;
            }
        } else if next_before.is_some() {
            moving_owed_merge_steps += 1;
        }
        if r.metrics.submissions > subs_before {
            moving_display_subs += 1;
        }
    }

    assert_eq!(
        moving_owed_merge_steps, 0,
        "no merge step may run while the moving view owes display cells (steps={moving_owed_merge_steps})"
    );
    assert!(
        moving_display_subs > 0,
        "moving view that owes cells must compose display redraws (subs={moving_display_subs})"
    );

    let (rest_view, rest_inv) = zoom_view(3648.0, 3648.0, view_rev);
    view_rev += 1;
    engine.set_view(rest_view, rest_inv);

    assert!(
        engine.backend().stamp.merge_pending(),
        "finish must still have remaining merge pages when view rests"
    );

    let mut merge_before_rest_sharp = 0usize;
    let mut rest_total_cells = 0usize;
    let mut first_rest = true;
    loop {
        assert!(Instant::now() < deadline, "rested pan view did not become current");
        if !first_rest {
            wait_for_demand(&engine, &wake_rx);
        }
        first_rest = false;
        let next_before = engine.backend().stamp.merging.as_ref().map(|m| m.next_page);
        engine.render_frame_at(ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        ts += 16_000_000;
        let r = engine.backend();
        let next_after = r.stamp.merging.as_ref().map(|m| m.next_page);
        let merged = match (next_before, next_after) {
            (Some(before), Some(after)) => after > before,
            (Some(_), None) => true,
            _ => false,
        };
        if merged {
            merge_before_rest_sharp += 1;
        }
        let rest_sharp = r.artwork_frame.as_ref().is_some_and(|f| f.view == rest_view)
            && r.scale_display.as_ref().is_some_and(|cache| {
                let shown = visible_cells(cache, 3648);
                if !shown.is_empty() {
                    rest_total_cells = shown.len();
                }
                !shown.is_empty() && shown.iter().all(|s| s.is_some())
            });
        if rest_sharp {
            break;
        }
    }

    assert!(rest_total_cells > 0, "rested view must compose display cells");
    assert_eq!(
        merge_before_rest_sharp, 0,
        "no merge step may run before every visible cell of the rested view is current (merge_before_rest_sharp={merge_before_rest_sharp})"
    );
    assert!(
        engine.backend().stamp.merge_pending(),
        "finish must still have merge pages remaining for the moving-without-owed phase"
    );

    let mut moving_idle_merge_steps = 0usize;
    for step in 1..=3usize {
        if !engine.backend().stamp.merge_pending() {
            break;
        }
        let (view, inv) = zoom_view(3648.0 + step as f32 * 16.0, 3648.0, view_rev);
        view_rev += 1;
        engine.set_view(view, inv);
        let next_start = engine.backend().stamp.merging.as_ref().map(|m| m.next_page);
        let mut stepped = false;
        let mut first_step = true;
        while !stepped {
            assert!(Instant::now() < deadline, "moving view with no owed cells did not advance finish");
            if !first_step {
                wait_for_demand(&engine, &wake_rx);
            }
            engine.render_frame_at(ts).unwrap();
            let _ = engine.poll_stamp_publication().unwrap();
            ts += 16_000_000;
            let r = engine.backend();
            if first_step {
                assert!(
                    r.scale_display.as_ref().is_none_or(|c| visible_cells(c, 3648 + step as u32 * 16).iter().all(|s| s.is_some())),
                    "moving step {step} inside the already-current window must owe no visible display cells"
                );
                first_step = false;
            }
            let next_now = r.stamp.merging.as_ref().map(|m| m.next_page);
            stepped = match (next_start, next_now) {
                (Some(before), Some(after)) => after > before,
                (Some(_), None) => true,
                _ => true,
            };
        }
        moving_idle_merge_steps += 1;
    }

    assert!(
        moving_idle_merge_steps > 0,
        "merge steps must go on when the moving view owes no display cells"
    );

    loop {
        assert!(Instant::now() < deadline, "finish did not settle after moving-idle phase");
        if engine.backend().next_frame() == layer_render::FrameDemand::Wait {
            let r = engine.backend();
            let settled = !engine.has_active_stroke()
                && !engine.has_pending_input()
                && !engine.has_pending_document_edits()
                && !engine.raster_backing_pending()
                && !r.has_pending_submission()
                && !r.stamp.merge_pending();
            if settled {
                break;
            }
            wait_for_demand(&engine, &wake_rx);
        }
        engine.render_frame_at(ts).unwrap();
        let _ = engine.poll_stamp_publication().unwrap();
        ts += 16_000_000;
    }

    assert!(engine.take_stamp_failures().is_empty());
    let rev2 = engine.document().target_raster(tid2).unwrap().clone();
    assert!(!rev2.wait_data().unwrap().tiles.is_empty());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stamp_merge_decode_wait_ignores_foreign_parked_result_with_wake_only() {
    use crate::{
        frame_demand::UnitWait,
        object_image_mips::{PreparedImageWork, PreparedMipTile, prepare_image_tile},
        residency::Class,
        scene::sources::SourceUse,
    };
    use layer_render::CanvasRenderer;
    use std::sync::mpsc;

    for hold_own_in_results in [false, true] {
        let extent = [512, 256];
        let mut doc = doc_with_color(extent, DocumentColor::default());
        let tid = target(&doc);
        let mut r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        let dabs = |color: [f32; 4]| -> Vec<Dab> {
            (0..2)
                .map(|c| make_dab([c as f32 * 256.0 + 128.0, 128.0], 40.0, color, 1.0, 1.0))
                .collect()
        };

        let s1_rev = layer_core::raster::RasterRevision::pending();
        submit_settled(&mut r, FramePacket {
            reset_layers: true,
            dabs: &dabs([0.1, 0.75, 0.2, 1.0]),
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 2, style.clone(), extent)],
            stamp_publication: Some((tid, &s1_rev)),
            ..packet(doc.scene(), extent)
        });
        let deadline = Instant::now() + Duration::from_secs(30);
        while !s1_rev.host_backed() {
            assert!(Instant::now() < deadline, "stroke 1 did not back");
            std::thread::sleep(Duration::from_millis(1));
        }
        paint_mut(&mut doc).raster = s1_rev.clone();

        submit_ready(&mut r, FramePacket {
            dabs: &dabs([0.9, 0.15, 0.1, 1.0]),
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, true, false, 0, 2, style.clone(), extent)],
            ..packet(doc.scene(), extent)
        }).unwrap();
        complete(&r);

        r.paint_layers.iter_mut().find(|l| l.id == tid).unwrap().pages.clear();
        {
            let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
            r.evict_raster(u64::MAX, &[], &[], &mut enc);
        }

        let (wake_tx, wake_rx) = mpsc::channel::<()>();
        let wake_tx = std::sync::Mutex::new(wake_tx);
        r.set_preparation_wake(Arc::new(move || {
            let _ = wake_tx.lock().unwrap().send(());
        }));

        let pub_rev = layer_core::raster::RasterRevision::pending();
        let view = packet(doc.scene(), extent).view;
        submit_ready(&mut r, FramePacket {
            dabs: &[],
            dab_batches: &[make_batch(tid, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
            stamp_publication: Some((tid, &pub_rev)),
            ..packet(doc.scene(), extent)
        }).unwrap();
        complete(&r);

        let mut entered_decode = false;
        while r.stamp.merging.is_some() {
            assert!(Instant::now() < deadline, "merge never entered MergeWait::Decode");
            if matches!(r.stamp.merging.as_ref().map(|m| &m.wait), Some(MergeWait::Decode)) {
                entered_decode = true;
                break;
            }
            if r.frame_demand() == layer_render::FrameDemand::Wait {
                wake_rx.recv_timeout(Duration::from_secs(5)).expect("merge did not wake while entering decode");
            }
            r.poll_pending(view).unwrap();
        }
        assert!(entered_decode, "cold source merge must enter MergeWait::Decode");

        while r.moving_decode.as_ref().is_some_and(|(_, q)| q.pending() && !q.ready()) {
            assert!(Instant::now() < deadline, "cold source decode did not land");
            wake_rx.recv_timeout(Duration::from_secs(5)).expect("decode did not wake");
        }

        let space = r.device.working_space();
        if hold_own_in_results {
            while let Some((work, charge)) = r.moving_decode.as_mut().and_then(|(_, q)| q.poll()) {
                r.source_results.push_back((space, work, charge));
            }
        } else {
            let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
            r.drain_image_decodes(&mut enc).unwrap();
            if enc.has_work() {
                r.uploads.finish(&enc);
                enc.submit(&r.queue);
                complete(&r);
            }
        }

        let foreign = layer_core::color::source::rgba8_source([1; 2], |_, _| [0, 0, 255, 255]);
        let pixels = prepare_image_tile(&foreign, [0; 2], space, &r.device.source_samples, None);
        r.source_results.push_front((
            space,
            PreparedImageWork::Image(PreparedMipTile {
                class: Class::Visible,
                use_: SourceUse::Native,
                id: layer_core::authored::PortableId::random(),
                source: foreign,
                coordinate: [0; 2],
                pixels,
            }),
            r.scene_tiers.ram.charge(0),
        ));
        r.installation = UnitWait::Parked(r.scene_tiers.display.wanting(Class::Visible, 1));
        while wake_rx.try_recv().is_ok() {}

        assert!(
            r.moving_decode.as_ref().is_none_or(|(_, q)| !q.pending() && !q.ready()),
            "test setup must leave no live decode in moving_decode"
        );
        assert!(r.image_decode_waiting(), "foreign parked result keeps global image_decode_waiting true");
        assert!(!r.has_ready_decodes(), "foreign parked result leaves has_ready_decodes false");

        let finish_deadline = Instant::now() + Duration::from_secs(10);
        while r.has_pending_submission() || r.stamp.merge_pending() {
            assert!(
                Instant::now() < finish_deadline,
                "merge stalled with foreign parked result (hold_own_in_results={hold_own_in_results}, wait={:?}, terms={:?})",
                r.stamp_merge_wait(),
                r.outstanding_terms(),
            );
            if r.frame_demand() == layer_render::FrameDemand::Wait {
                wake_rx.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| {
                    panic!(
                        "scheduler slept with no wake while merge waited on foreign parked result (hold_own_in_results={hold_own_in_results}, wait={:?}, terms={:?})",
                        r.stamp_merge_wait(),
                        r.outstanding_terms(),
                    )
                });
            }
            r.poll_pending(view).unwrap();
        }
        assert!(pub_rev.try_data().is_some(), "merge must publish finished raster (hold_own_in_results={hold_own_in_results})");
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn restore_preparation_reports_real_wait_for_parked_result_and_yields_stamp_display_turn() {
    use crate::{
        frame_demand::{Input, Outstanding, Producer, UnitWait},
        object_image_mips::{PreparedImageWork, PreparedMipTile, prepare_image_tile},
        residency::Class,
        scene::sources::SourceUse,
    };
    use layer_render::CanvasRenderer;
    use std::sync::mpsc;

    let extent = [4352, 256];
    let color = DocumentColor::default();
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let (_layer1, tid1) = crate::test_support::add_paint(&mut artwork, "paint 1", extent);
    let (_layer2, tid2) = crate::test_support::add_paint(&mut artwork, "paint 2", extent);
    let mut doc = layer_core::Document::from_artwork(artwork).unwrap();
    let mut r = WgpuRasterizer::new_native_headless(color).unwrap();
    let style = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let dabs = |count: usize, color: [f32; 4]| -> Vec<Dab> {
        (0..count)
            .map(|c| make_dab([c as f32 * 256.0 + 128.0, 128.0], 40.0, color, 1.0, 1.0))
            .collect()
    };

    let s1_rev = layer_core::raster::RasterRevision::pending();
    submit_settled(&mut r, FramePacket {
        reset_layers: true,
        dabs: &dabs(1, [0.1, 0.75, 0.2, 1.0]),
        dab_batches: &[make_batch(tid1, 1, DabBatchKind::Persistent, true, true, 0, 1, style.clone(), extent)],
        stamp_publication: Some((tid1, &s1_rev)),
        ..packet(doc.scene(), extent)
    });
    let deadline = Instant::now() + Duration::from_secs(30);
    while !s1_rev.host_backed() {
        assert!(Instant::now() < deadline, "layer 1 stroke did not back");
        std::thread::sleep(Duration::from_millis(1));
    }
    paint_mut(&mut doc).raster = s1_rev.clone();

    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let wake_tx = std::sync::Mutex::new(wake_tx);
    r.set_preparation_wake(Arc::new(move || {
        let _ = wake_tx.lock().unwrap().send(());
    }));

    submit_ready(&mut r, FramePacket {
        dabs: &dabs(17, [0.9, 0.15, 0.1, 1.0]),
        dab_batches: &[make_batch(tid2, 2, DabBatchKind::Persistent, true, false, 0, 17, style.clone(), extent)],
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);

    let pub_rev = layer_core::raster::RasterRevision::pending();
    let view = packet(doc.scene(), extent).view;
    submit_ready(&mut r, FramePacket {
        dabs: &[],
        dab_batches: &[make_batch(tid2, 2, DabBatchKind::Persistent, false, true, 0, 0, style.clone(), extent)],
        stamp_publication: Some((tid2, &pub_rev)),
        ..packet(doc.scene(), extent)
    }).unwrap();
    complete(&r);
    assert!(r.stamp.merge_pending(), "layer 2 stroke must be merging");

    r.paint_layers.iter_mut().find(|l| l.id == tid1).unwrap().pages.clear();
    {
        let mut enc = submission::CommandEncoder::new(&r.device, &Default::default());
        r.evict_raster(u64::MAX, &[], &[], &mut enc);
    }

    let store = crate::test_support::GatedStore::new(&layer_core::Editor::new(doc.clone()).retained_tiles(), false);
    let mut erase_dab = crate::layer_tests::dab([0.; 4]);
    erase_dab.center = layer_core::Point { x: 128., y: 128. };
    let erase_batch = crate::test_support::dab_batch(tid1, crate::tests::unfed_erase_style(), erase_dab.bounds());
    let restore_frame = FramePacket {
        dabs: std::slice::from_ref(&erase_dab),
        dab_batches: std::slice::from_ref(&erase_batch),
        reset_layers: true,
        ..packet(doc.scene(), extent)
    };
    while r.restore_preparation() != Some(Outstanding::Blocked(Input::Decode)) {
        assert!(Instant::now() < deadline, "restore did not enter decode wait: {:?}", r.restore_preparation());
        assert!(!r.raster_dependencies_ready(restore_frame, None));
        std::thread::sleep(Duration::from_millis(1));
    }
    store.gate.release();
    while r.moving_decode.as_ref().is_some_and(|(_, q)| q.pending() && !q.ready()) {
        assert!(Instant::now() < deadline, "restore decode did not land");
        wake_rx.recv_timeout(Duration::from_secs(5)).expect("restore decode did not wake");
    }

    let space = r.device.working_space();
    while let Some((work, charge)) = r.moving_decode.as_mut().and_then(|(_, q)| q.poll()) {
        r.source_results.push_back((space, work, charge));
    }
    let foreign = layer_core::color::source::rgba8_source([1; 2], |_, _| [0, 0, 255, 255]);
    let foreign_key = crate::object_image_mips::DecodeKey::Image(Arc::downgrade(&foreign), [0; 2]);
    let pixels = prepare_image_tile(&foreign, [0; 2], space, &r.device.source_samples, None);
    r.source_results.push_front((
        space,
        PreparedImageWork::Image(PreparedMipTile {
            class: Class::Visible,
            use_: SourceUse::Native,
            id: layer_core::authored::PortableId::random(),
            source: foreign,
            coordinate: [0; 2],
            pixels,
        }),
        r.scene_tiers.ram.charge(0),
    ));
    r.installation = UnitWait::Parked(r.scene_tiers.display.wanting(Class::Visible, 1));
    while wake_rx.try_recv().is_ok() {}

    assert!(r.moving_decode.as_ref().is_none_or(|(_, q)| !q.pending() && !q.ready()));
    assert_eq!(
        r.restore_preparation(),
        Some(Outstanding::Blocked(Input::Residency)),
        "restore_preparation must report Residency when only a parked result remains"
    );
    assert_eq!(
        UnitWait::input(Producer::Decode(Arc::from([foreign_key]))).observe(&r),
        crate::frame_demand::Turn::Dormant,
        "Producer::Decode must report Dormant (Residency) when its tile is parked in source_results"
    );
    assert_eq!(
        r.stamp_display_turn_demand(),
        None,
        "parked restore must yield the display turn so the merge can run"
    );

    let finish_deadline = Instant::now() + Duration::from_secs(10);
    while r.has_pending_submission() || r.stamp.merge_pending() {
        assert!(
            Instant::now() < finish_deadline,
            "merge stalled behind parked restore (restore={:?}, turn={:?}, terms={:?})",
            r.restore_preparation(),
            r.stamp_display_turn_demand(),
            r.outstanding_terms(),
        );
        if r.frame_demand() == layer_render::FrameDemand::Wait {
            wake_rx.recv_timeout(Duration::from_secs(2)).unwrap_or_else(|_| {
                panic!(
                    "scheduler slept with no wake behind parked restore (restore={:?}, turn={:?}, terms={:?})",
                    r.restore_preparation(),
                    r.stamp_display_turn_demand(),
                    r.outstanding_terms(),
                )
            });
        }
        r.poll_pending(view).unwrap();
    }
    assert!(pub_rev.try_data().is_some(), "merge must publish finished raster behind parked restore");
}
