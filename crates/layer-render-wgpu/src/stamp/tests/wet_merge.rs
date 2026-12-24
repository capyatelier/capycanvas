use super::*;
use crate::test_support::{StampMerge, float_pixels, take_stamp_merges};

const EXTENT: [u32; 2] = [512, 256];
const U8: DocumentColor = DocumentColor { space: RgbSpace::Srgb, depth: SampleDepth::U8 };

fn whole_page(origin: [u32; 2]) -> StampMerge {
    (origin, PixelRect::full([PAGE_SIZE; 2]), [32, 32])
}

fn wet_style(change: impl FnOnce(&mut DabStyle)) -> DabStyle {
    let mut brush = default_brush(DefaultBrushPreset::HogFlat);
    brush.diameter = 24.0;
    let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    change(&mut style);
    assert!(style.stamp_wet_mix());
    style
}

fn wet_dab(center: [f32; 2]) -> Dab {
    make_dab(center, 12.0, [0.7, 0.2, 0.1, 1.0], 0.9, 0.8)
}

fn layer_page(r: &WgpuRasterizer, tid: SourceTarget, coordinate: [u32; 2]) -> &crate::LayerPage {
    r.paint_layers.iter().find(|layer| layer.id == tid).unwrap().pages.iter().find(|page| page.coordinate == coordinate).unwrap()
}

fn add_incomplete_page(r: &mut WgpuRasterizer, tid: SourceTarget, coordinate: [u32; 2]) {
    let intent = r.raster_intent(tid, layer_core::raster::RasterPlane::Color, coordinate).unwrap();
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let submission = encoder.submission();
    let mut page = r.create_page(coordinate, "incomplete clear page");
    let write = page.primary.initialize(&submission).unwrap().completed(false);
    write.value().clear(&r.zero_pages, &mut encoder);
    write.publish(intent.version().clone());
    page.primary_needs_clear = false;
    r.paint_layers.iter_mut().find(|layer| layer.id == tid).unwrap().pages.push(page);
    encoder.submit(&r.queue);
}

struct Lift {
    merges: Vec<StampMerge>,
    pages: Vec<Vec<[f32; 4]>>,
}

fn lift(ground: Option<Dab>, style: &DabStyle, dabs: &[Dab], incomplete: &[[u32; 2]]) -> Lift {
    let doc = doc_with_color(EXTENT, U8);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(U8).unwrap();
    submit_settled(&mut r, packet(doc.scene(), EXTENT));
    if let Some(ground) = ground {
        let dry = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
        submit_settled(&mut r, FramePacket {
            dabs: &[ground],
            dab_batches: &[make_batch(tid, 1, DabBatchKind::Persistent, true, true, 0, 1, dry, EXTENT)],
            ..packet(doc.scene(), EXTENT)
        });
    }
    let batch = |start, end, count| make_batch(tid, 2, DabBatchKind::Persistent, start, end, 0, count, style.clone(), EXTENT);
    submit_ready(&mut r, FramePacket { dabs, dab_batches: &[batch(true, false, dabs.len() as u32)], ..packet(doc.scene(), EXTENT) }).unwrap();
    complete(&r);
    let live = canonical_pixels(&mut r);
    for &page in incomplete {
        add_incomplete_page(&mut r, tid, page);
    }
    take_stamp_merges();
    submit_settled(&mut r, FramePacket { dab_batches: &[batch(false, true, 0)], ..packet(doc.scene(), EXTENT) });
    let merges = take_stamp_merges();
    if style.rendering.wet_edge == 0.0 {
        assert!(canonical_pixels(&mut r) == live, "the merged stroke must look like the live one");
    }
    let pages = [[0, 0], [1, 0]].into_iter()
        .filter(|&at| r.paint_layers.iter().any(|layer| layer.pages.iter().any(|page| page.coordinate == at)))
        .map(|at| float_pixels(&r, layer_page(&r, tid, at).active().value_texture()))
        .collect();
    Lift { merges, pages }
}

#[test]
fn a_wet_stroke_merges_only_the_slots_it_painted_into_a_clear_page() {
    let one = lift(None, &wet_style(|_| {}), &[wet_dab([160.0, 96.0])], &[]);
    assert_eq!(one.merges, [([0, 0], PixelRect::new(128, 64, 192, 128), [8, 8])]);
    assert!(one.pages[0].iter().any(|pixel| pixel[3] > 0.0));
}

#[test]
fn a_wet_merge_leaves_the_holes_between_its_slots_clear() {
    let (style, dabs) = (wet_style(|_| {}), [wet_dab([32.0, 32.0]), wet_dab([160.0, 96.0])]);
    let bounded = lift(None, &style, &dabs, &[]);
    assert_eq!(bounded.merges, [([0, 0], PixelRect::new(0, 0, 192, 128), [24, 16])]);
    let full = lift(None, &style, &dabs, &[[0, 0]]);
    assert_eq!(full.merges, [whole_page([0, 0])], "an incomplete page is written whole");
    assert!(bounded.pages == full.pages, "a bounded merge must leave the pixels a whole-page merge does");
}

#[test]
fn a_page_only_the_wet_edge_reaches_merges_nothing() {
    let style = wet_style(|style| {
        style.rendering.wet_edge = 0.6;
        style.rendering.edge_width = 12.0;
    });
    let dabs = [wet_dab([240.0, 96.0])];
    let bounded = lift(None, &style, &dabs, &[]);
    assert_eq!(bounded.merges, [([0, 0], PixelRect::new(192, 64, 256, 128), [8, 8])]);
    let full = lift(None, &style, &dabs, &[[0, 0], [1, 0]]);
    assert_eq!(full.merges, [whole_page([0, 0]), whole_page([256, 0])]);
    assert_eq!(bounded.pages.len(), 2);
    assert!(bounded.pages[1].iter().all(|pixel| *pixel == [0.0; 4]));
    assert!(bounded.pages == full.pages);
}

#[test]
fn a_full_wet_edge_at_a_slot_border_merges_like_a_whole_page() {
    let edged = wet_style(|style| {
        style.rendering.wet_edge = 1.0;
        style.rendering.burnt_edge = 1.0;
        style.rendering.edge_width = 16.0;
    });
    let cases = [
        ([179.0, 96.0], PixelRect::new(128, 64, 192, 128)),
        ([190.0, 96.0], PixelRect::new(128, 64, 256, 128)),
        ([192.0, 128.0], PixelRect::new(128, 64, 256, 192)),
    ];
    for (center, written) in cases {
        let dabs = [wet_dab(center)];
        let bounded = lift(None, &edged, &dabs, &[]);
        assert_eq!(bounded.merges, [([0, 0], written, [written.width() / 8, written.height() / 8])], "{center:?}");
        let full = lift(None, &edged, &dabs, &[[0, 0]]);
        assert_eq!(full.merges, [whole_page([0, 0])], "{center:?}");
        assert!(full.pages != lift(None, &wet_style(|_| {}), &dabs, &[]).pages, "{center:?}: the wet edge must show");
        for (at, (bounded, full)) in bounded.pages[0].iter().zip(&full.pages[0]).enumerate() {
            let [x, y] = [at as u32 % PAGE_SIZE, at as u32 / PAGE_SIZE];
            assert_eq!(bounded.map(f32::to_bits), full.map(f32::to_bits), "{center:?} at {:?}", [x, y]);
        }
    }
}

#[test]
fn a_wet_stroke_over_paint_merges_its_whole_page() {
    let ground = make_dab([40.0, 200.0], 20.0, [0.1, 0.4, 0.8, 1.0], 1.0, 1.0);
    let over = lift(Some(ground), &wet_style(|_| {}), &[wet_dab([160.0, 96.0])], &[]);
    assert_eq!(over.merges, [whole_page([0, 0])]);
    assert!(over.pages[0][(200 * PAGE_SIZE + 40) as usize][3] > 0.9, "the ground must survive");
}

#[test]
fn a_dry_stroke_overwrites_its_whole_page() {
    let dry = stamp_style(BrushAccumulation::Flow, 1.0, BlendSpace::Linear, BrushBlendMode::Normal);
    let merged = lift(None, &dry, &[wet_dab([160.0, 96.0])], &[]);
    assert_eq!(merged.merges, [whole_page([0, 0])]);
}

#[test]
fn a_wet_merge_restarted_after_a_dropped_commit_rewrites_the_pages_it_already_painted() {
    let extent = [1536, 1536];
    let doc = doc_with_color(extent, U8);
    let tid = target(&doc);
    let mut r = WgpuRasterizer::new_native_headless(U8).unwrap();
    submit_settled(&mut r, packet(doc.scene(), extent));
    let dabs: Vec<Dab> = (0..36).map(|i| wet_dab([(i % 6 * PAGE_SIZE + 160) as f32, (i / 6 * PAGE_SIZE + 96) as f32])).collect();
    let batch = |start, end, count| make_batch(tid, 1, DabBatchKind::Persistent, start, end, 0, count, wet_style(|_| {}), extent);
    submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &[batch(true, false, 36)], ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    let live = canonical_pixels(&mut r);
    submit_ready(&mut r, FramePacket { dab_batches: &[batch(false, true, 0)], ..packet(doc.scene(), extent) }).unwrap();
    complete(&r);
    let encoder = |r: &WgpuRasterizer| crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let mut painted = encoder(&r);
    assert!(r.step_stamp_merge(&mut painted).unwrap());
    r.uploads.finish(&painted);
    painted.submit(&r.queue);
    r.reconcile_stamp_frame();
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, 32);
    let mut dropped = encoder(&r);
    assert!(r.step_stamp_merge(&mut dropped).unwrap());
    assert!(!r.stamp.merge_pending());
    r.uploads.finish(&dropped);
    drop(dropped);
    r.reconcile_stamp_frame();
    assert_eq!(r.stamp.merging.as_ref().unwrap().next_page, 0);

    take_stamp_merges();
    submit_settled(&mut r, packet(doc.scene(), extent));
    let merges = take_stamp_merges();
    assert_eq!(merges.len(), 36);
    let whole = merges.iter().filter(|merge| **merge == whole_page(merge.0)).count();
    assert_eq!(whole, 32, "pages whose first merge reached the GPU hold paint, so they are written whole");
    assert!(canonical_pixels(&mut r) == live);
}
