use super::wet::{Gpu, Timing, Watermark, EPSILON, STALEST};
use crate::layer_tests::{batch, dab, placement::{paint, paint_document, paint_mut, set_source, target}};
use crate::test_support::{float_pixels, packet, submit_ready};
use crate::WgpuRasterizer;
use layer_core::{color::LayerColorMode, raster::{RasterPlane, RasterRevision}, BrushExecution, DefaultBrushPreset, Document, Point, Selection, SourceTarget, StrokeId, StrokeTool};
use layer_render::{CanvasRenderer, DabBatch, DabStyle, FramePacket};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const EXTENT: [u32; 2] = [512, 512];
const WIDE: [u32; 2] = [2048, 2048];
const DEADLINE: Duration = Duration::from_secs(30);
const STORED: f32 = 0.006;

fn wash() -> DabStyle {
    DabStyle::for_brush(&layer_core::default_brush(DefaultBrushPreset::WatercolorWash), StrokeTool::Brush)
}

fn drying() -> DabStyle {
    let mut style = wash();
    let transport = style.transport.as_mut().unwrap();
    (transport.distance, transport.water_load) = (0., 0.);
    style
}

fn dry() -> DabStyle { crate::tests::test_style(BrushExecution::Dry) }

fn ink(center: [f32; 2], radius: f32, color: [f32; 4]) -> layer_render::Dab {
    let mut ink = dab(color);
    ink.center = Point { x: center[0], y: center[1] };
    ink.radii = [radius; 2];
    ink
}

fn blue(center: [f32; 2], radius: f32) -> layer_render::Dab { ink(center, radius, [0.2, 0.3, 0.8, 1.]) }

fn stroke_of(layer: &Document, style: DabStyle, id: u64, dab: &layer_render::Dab) -> DabBatch {
    DabBatch { stroke_id: StrokeId(id), style, damage: dab.bounds(), ..batch(target(layer)) }
}

fn draw_in(r: &mut WgpuRasterizer, layer: &mut Document, extent: [u32; 2], style: DabStyle, id: u64, dab: layer_render::Dab, pen_up: bool) {
    let stroke = stroke_of(layer, style, id, &dab);
    if pen_up { paint_mut(layer).raster = RasterRevision::pending(); }
    submit_ready(r, FramePacket { dabs: &[dab], dab_batches: &[stroke], ..packet(layer.scene(), extent) }).unwrap();
}

fn draw(r: &mut WgpuRasterizer, layer: &mut Document, style: DabStyle, id: u64, dab: layer_render::Dab, pen_up: bool) {
    draw_in(r, layer, EXTENT, style, id, dab, pen_up);
}

fn idle_in(r: &mut WgpuRasterizer, layer: &Document, extent: [u32; 2]) {
    submit_ready(r, FramePacket { composite_all: false, ..packet(layer.scene(), extent) }).unwrap();
}

fn idle(r: &mut WgpuRasterizer, layer: &Document) { idle_in(r, layer, EXTENT); }

fn until_in(r: &mut WgpuRasterizer, layer: &Document, extent: [u32; 2], what: &str, mut done: impl FnMut(&mut WgpuRasterizer) -> bool) {
    let started = Instant::now();
    while !done(r) {
        assert!(started.elapsed() < DEADLINE, "{what}");
        std::thread::sleep(Duration::from_millis(5));
        idle_in(r, layer, extent);
    }
}

fn until(r: &mut WgpuRasterizer, layer: &Document, what: &str, done: impl FnMut(&mut WgpuRasterizer) -> bool) { until_in(r, layer, EXTENT, what, done); }

fn frozen(r: &WgpuRasterizer, target: SourceTarget) -> bool { r.wet.target(target).is_some_and(|wet| wet.frozen) }

fn settled(r: &WgpuRasterizer, target: SourceTarget) -> bool { frozen(r, target) && !r.wet.writing() }

fn current(r: &WgpuRasterizer, target: SourceTarget) -> usize {
    r.wet.target(target).map_or(0, |wet| wet.layer.tiles().filter(|tile| wet.current(*tile)).count())
}

fn groups(r: &WgpuRasterizer, target: SourceTarget) -> std::collections::BTreeSet<(super::Entry, usize, usize, usize)> {
    r.wet.target(target).unwrap().layer.groups.keys().copied().collect()
}

fn stale(r: &WgpuRasterizer, target: SourceTarget) -> usize { r.wet.target(target).map_or(0, |wet| wet.stale().count()) }

fn live_pixels(r: &WgpuRasterizer, target: SourceTarget, tile: [u32; 2]) -> Vec<[f32; 4]> {
    let Some(page) = r.paint_layers.iter().find(|layer| layer.id == target).unwrap().pages.iter().find(|page| page.coordinate == tile) else {
        return vec![[0.; 4]; (crate::PAGE_SIZE * crate::PAGE_SIZE) as usize];
    };
    let version = r.current_raster_version(target, RasterPlane::Color, tile).unwrap();
    float_pixels(r, &page.active().read(version, None).unwrap().value().texture)
}

fn wet_pixels(r: &WgpuRasterizer, target: SourceTarget) -> BTreeMap<[u32; 2], Vec<[f32; 4]>> {
    let tiles: Vec<_> = r.wet.target(target).map_or_else(Vec::new, |wet| wet.layer.tiles().collect());
    tiles.into_iter().map(|tile| (tile, live_pixels(r, target, tile))).collect()
}

fn stored_pixels(r: &mut WgpuRasterizer, target: SourceTarget, tile: [u32; 2]) -> Vec<[f32; 4]> {
    let read = crate::test_support::submit_encoded(r, |r, encoder| crate::test_support::query_ready(r, encoder, |r, encoder|
        r.raw_layer_tile(target, tile, crate::residency::Class::Visible, crate::frame_demand::Allowance::Fresh, encoder).map(|tile| tile.map(crate::source_access::Sampled::uncertified))));
    read.map_or_else(|| vec![[0.; 4]; (crate::PAGE_SIZE * crate::PAGE_SIZE) as usize], |read| float_pixels(r, &read.texture))
}

fn shown(r: &mut WgpuRasterizer, [x, y]: [u32; 2]) -> [f32; 4] {
    let plan = r.scale_display.as_ref().unwrap().plan;
    assert_eq!(plan.level, 0);
    crate::scene::scale::tests::display_pixels(r)[((y - plan.bounds.min_y()) * plan.size[0] + x - plan.bounds.min_x()) as usize]
}

fn at(pixels: &[[f32; 4]], [x, y]: [u32; 2]) -> [f32; 4] { pixels[(y % crate::PAGE_SIZE * crate::PAGE_SIZE + x % crate::PAGE_SIZE) as usize] }

fn difference(a: &[[f32; 4]], b: &[[f32; 4]]) -> f32 {
    a.iter().zip(b).flat_map(|(a, b)| a.iter().zip(b).map(|(a, b)| (a - b).abs())).fold(0., f32::max)
}

fn backed(layer: &Document) {
    let data = paint(layer).raster.wait_data().unwrap();
    for tile in data.tiles.values() { tile.wait_backing().unwrap(); }
}

fn reopened_in(layer: &Document, extent: [u32; 2]) -> WgpuRasterizer {
    backed(layer);
    let mut fresh = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_ready(&mut fresh, packet(layer.scene(), extent)).unwrap();
    fresh
}

fn reopened(layer: &Document) -> WgpuRasterizer { reopened_in(layer, EXTENT) }

fn holds_its_wash(layer: &Document, extent: [u32; 2], wash: &BTreeMap<[u32; 2], Vec<[f32; 4]>>) {
    let target = target(layer);
    let mut fresh = reopened_in(layer, extent);
    for (tile, pixels) in wash {
        let error = difference(&stored_pixels(&mut fresh, target, *tile), pixels);
        assert!(error <= STORED, "tile {tile:?} reopens as the wash it captured: {error}");
    }
}

fn hand_off(r: &mut WgpuRasterizer, layer: &mut Document) {
    paint_mut(layer).raster = RasterRevision::pending();
    r.end_wash(target(layer), paint(layer).raster.identity());
}

fn trail(layer: &Document, id: u64, points: &[[f32; 2]], radius: f32) -> (Vec<layer_render::Dab>, DabBatch) {
    let dabs: Vec<_> = points.iter().map(|&center| blue(center, radius)).collect();
    let damage = dabs.iter().map(|dab| dab.bounds()).reduce(|a, b| a.union(b)).unwrap();
    let stroke = DabBatch { dab_count: dabs.len() as u32, damage, ..stroke_of(layer, wash(), id, &dabs[0]) };
    (dabs, stroke)
}

fn wide_wash(r: &mut WgpuRasterizer, layer: &Document) -> (SourceTarget, Vec<layer_render::Dab>) {
    let points: Vec<_> = (0..16).map(|i| [128. + 230. * (i % 8) as f32, 800. + 400. * (i / 8) as f32]).collect();
    let (dabs, stroke) = trail(layer, 1, &points, 100.);
    submit_ready(r, FramePacket { dabs: &dabs, dab_batches: &[stroke], ..packet(layer.scene(), WIDE) }).unwrap();
    (target(layer), dabs)
}

#[test]
fn a_wash_writes_its_layer_and_keeps_changing_it_after_pen_up() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "flowing wash");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    let painted = live_pixels(&r, target, [0, 0]);
    assert!(at(&painted, [200, 200])[3] > 0., "the first accepted frame writes pigment into the layer");
    assert!(shown(&mut r, [200, 200])[3] > 0., "the first accepted frame composes the layer");
    let version = r.current_raster_version(target, RasterPlane::Color, [0, 0]).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    assert!(r.current_raster_version(target, RasterPlane::Color, [0, 0]).unwrap().matches(&version) != Some(true), "a step writes a new version");
    assert_ne!(live_pixels(&r, target, [0, 0]), painted, "the wash moves the layer with no new dabs");
}

#[test]
fn inked_tiles_are_written_in_their_frame_and_the_rest_catch_up_within_the_share() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(WIDE, "paced wash");
    let (target, dabs) = wide_wash(&mut r, &layer);
    let (tiles, budget) = (r.wet.target(target).unwrap().layer.tiles().count(), r.wet.budget());
    assert!(tiles > budget + 8, "the trail spans more tiles than one frame writes: {tiles}");
    let wet = r.wet.target(target).unwrap();
    assert!(layer_render::watercolor_footprint(&dabs, false, wet.tiles()).all(|tile| wet.current(tile)), "every inked tile is written in its frame");
    let centres: Vec<_> = dabs.iter().map(|dab| [dab.center.x as u32, dab.center.y as u32]).collect();
    assert!(centres.iter().all(|&centre| at(&live_pixels(&r, target, centre.map(|v| v / crate::PAGE_SIZE)), centre)[3] > 0.), "every dab shows its paint in its frame");
    std::thread::sleep(Duration::from_millis(40));
    idle_in(&mut r, &layer, WIDE);
    let written = current(&r, target);
    assert!(written > 0 && written <= budget, "a stepping frame writes at most its budget: {written}");
    until_in(&mut r, &layer, WIDE, "the frozen wash catches up", |r| settled(r, target));
}

#[test]
fn the_write_budget_halves_on_render_thread_time_even_when_the_gpu_has_room() {
    let mut wet = super::Wet::default();
    let period = 1_000_000_000 / 60;
    let budgets: Vec<_> = [(Gpu::Elapsed(period / 4), period), (Gpu::Elapsed(period / 4), period / 4), (Gpu::Missing, period), (Gpu::Missing, period / 4)]
        .into_iter().map(|(gpu, cpu)| { wet.timed(cpu, gpu); wet.budget() }).collect();
    assert_eq!(budgets, [6, 7, 4, 4], "frame CPU over 0.8 of the period halves the budget, and only a GPU sample within its share grows it");
}

#[test]
fn the_write_budget_halves_after_a_slow_frame_and_recovers_one_tile_a_frame() {
    let mut wet = super::Wet::default();
    let period = 1_000_000_000 / 60;
    let slow: Vec<_> = (0..4).map(|_| { wet.timed(0, Gpu::Elapsed(period)); wet.budget() }).collect();
    assert_eq!(slow, [6, 3, 2, 2], "a frame over 0.8 of the display period halves the budget, to no fewer than two");
    let fast: Vec<_> = (0..40).map(|_| { wet.timed(0, Gpu::Elapsed(period / 2)); wet.budget() }).collect();
    assert_eq!(fast, (3..=36).chain([36; 6]).collect::<Vec<_>>(), "each frame within its share adds one tile, to at most 36");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(WIDE, "timed wash");
    wide_wash(&mut r, &layer);
    until_in(&mut r, &layer, WIDE, "a flowing wash times its frames", |r| r.wet.budget() != 12);
}

#[test]
fn a_frame_is_timed_from_its_ready_turn_through_its_submission_and_not_while_parked() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "timed turns");
    idle(&mut r, &layer);
    let frame = FramePacket { composite_all: false, ..packet(layer.scene(), EXTENT) };
    let span = |r: &mut WgpuRasterizer, parked: Duration, working: Duration| -> Duration {
        r.poll_pending(frame.view).unwrap();
        crate::test_support::pace(r);
        assert!(matches!(r.submission_turn(frame, None), layer_render::SubmissionTurn::Ready(_)), "an idle frame is ready");
        std::thread::sleep(parked);
        let layer_render::SubmissionTurn::Ready(ready) = r.submission_turn(frame, None) else { panic!("an idle frame is ready again") };
        std::thread::sleep(working);
        r.submit_ready(ready, frame).unwrap();
        Duration::from_nanos(r.wet.newest_cpu_ns().unwrap())
    };
    let (parked, working) = (Duration::from_millis(200), Duration::from_millis(30));
    let span_parked = span(&mut r, parked, Duration::ZERO);
    assert!(span_parked < parked, "time parked between attempts is not frame time: {span_parked:?}");
    let span_working = span(&mut r, Duration::ZERO, working);
    assert!(span_working >= working, "work between readiness and submission is frame time: {span_working:?}");
}

#[test]
fn a_frame_without_a_gpu_sample_changes_neither_rate_streak() {
    let mut wet = super::Wet::default();
    wet.set_display_rate(90);
    let mut frames = |gpus: Vec<Gpu>| -> Vec<u8> { gpus.into_iter().map(|gpu| { wet.stepped(5_000_000); wet.timed(5_000_000, gpu); wet.strain() }).collect() };
    let late = frames([Gpu::Elapsed(9_500_000); 7].into_iter().chain([Gpu::Missing, Gpu::Elapsed(9_500_000)]).collect());
    assert_eq!(late[7..], [0, 1], "a missing sample neither ends nor extends eight late frames: {late:?}");
    let spare = frames([Gpu::Elapsed(5_500_000); 7].into_iter().chain([Gpu::Missing, Gpu::Elapsed(5_500_000)]).collect());
    assert_eq!(spare[7..], [1, 0], "a missing sample neither ends nor extends eight spare frames: {spare:?}");
}

#[test]
fn each_frame_is_judged_once_by_its_own_gpu_sample_in_submission_order() {
    let mut wet = super::Wet::default();
    let (period, now) = (1_000_000_000 / 60, Instant::now());
    for frame in 1..=3 { wet.submitted_frame(Instant::now(), Timing::Awaiting(frame)); }
    wet.observe(vec![(2, Some(period / 4)), (7, Some(period))], now);
    assert_eq!(wet.budget(), 12, "a later frame's sample waits for the earlier frame's, and another frame's sample is ignored");
    wet.observe(vec![(1, Some(period))], now);
    assert_eq!(wet.budget(), 7, "the late first frame halves the budget, then the second frame's own sample adds one");
    wet.observe(vec![(3, None)], now);
    wet.observe(vec![(3, Some(period))], now);
    assert_eq!(wet.budget(), 7, "a failed sample leaves the budget, and a frame is judged once");
    for frame in 4..=12 { wet.submitted_frame(Instant::now(), Timing::Awaiting(frame)); }
    wet.observe(vec![(5, Some(period / 4))], now);
    assert_eq!(wet.budget(), 7, "an outstanding sample holds later frames back however many are waiting");
    wet.observe(vec![(4, None)], now);
    assert_eq!(wet.budget(), 8, "a cancelled sample stops holding later frames back");
}

#[test]
fn a_valid_sample_delivered_many_frames_later_still_judges_its_frame() {
    let mut wet = super::Wet::default();
    for submission in 1..=50u64 {
        wet.submitted_frame(Instant::now() - Duration::from_millis(2), if submission % 5 == 1 { Timing::Awaiting(submission) } else { Timing::Absent });
        let delivered = submission.checked_sub(10).filter(|frame| frame % 5 == 1);
        wet.observe(delivered.map(|frame| (frame, Some(15_000_000))).into_iter().collect(), Instant::now());
    }
    assert_eq!((wet.budget(), wet.strain()), (2, 1),
        "eight 15 ms samples, each delivered ten submissions later between unsampled frames, halve the budget and engage tick dropping");
}

#[test]
fn without_gpu_timestamps_cpu_headroom_raises_the_budget_only_while_completions_keep_pace() {
    let mut wet = super::Wet::default();
    let period = Duration::from_nanos(1_000_000_000 / 60);
    let completion = |wet: &mut super::Wet| { let done = Arc::new(OnceLock::new()); wet.submitted_frame(Instant::now(), Timing::Completion(done.clone())); done };
    let paced = completion(&mut wet);
    wet.observe(Vec::new(), Instant::now());
    assert_eq!(wet.budget(), 12, "a frame waits for its completion");
    paced.set(Instant::now()).unwrap();
    wet.observe(Vec::new(), Instant::now());
    assert_eq!(wet.budget(), 13, "a cheap frame whose work completed within its share adds one");
    completion(&mut wet).set(Instant::now() + period).unwrap();
    wet.observe(Vec::new(), Instant::now());
    completion(&mut wet);
    wet.observe(Vec::new(), Instant::now() + period);
    assert_eq!(wet.budget(), 13, "a completion later than its share, or none by then, adds nothing");
    wet.timed(period.as_nanos() as u64, Gpu::Paced(true));
    assert_eq!(wet.budget(), 7, "render-thread time over its share still halves the budget");
}

#[test]
fn only_work_completed_within_its_share_lets_the_solver_recover() {
    let mut wet = super::Wet::default();
    wet.set_display_rate(120);
    let mut frames = |cpu_ms: u64, on_time: bool| -> Vec<u8> { (0..8).map(|_| { wet.timed(cpu_ms * 1_000_000, Gpu::Paced(on_time)); wet.strain() }).collect() };
    assert_eq!(frames(9, false).last(), Some(&1), "eight frames over 0.8 of the period engage strain");
    let late = frames(2, false);
    assert!(late.iter().all(|s| *s == 1), "cheap frames whose work completes late do not clear strain: {late:?}");
    assert_eq!(frames(2, true).last(), Some(&0), "eight cheap frames whose work completes within its share restore full pace");
}

#[test]
fn a_step_that_fits_in_its_frame_keeps_the_display_rate() {
    let mut wet = super::Wet::default();
    wet.set_display_rate(90);
    for _ in 0..60 {
        wet.stepped(5_000_000);
        wet.timed(5_000_000, Gpu::Elapsed(7_000_000));
    }
    assert_eq!((wet.display_rate(), wet.strain()), (90, 0), "a 5 ms step whose 7 ms GPU and 5 ms CPU frame fits an 11.1 ms period keeps full pace");
}

#[test]
fn the_wash_steps_at_the_display_rate_and_one_rate_lower_under_load() {
    let mut wet = super::Wet::default();
    for hertz in [120, 45, 90] {
        wet.set_display_rate(hertz);
        assert_eq!(wet.display_rate(), hertz, "{hertz} Hz");
    }
    let load = |wet: &mut super::Wet, frames: usize, step_ms: f64, gpu_ms: f64, cpu_ms: f64| -> Vec<u8> {
        (0..frames).map(|_| { wet.stepped((step_ms * 1e6) as u64); wet.timed((cpu_ms * 1e6) as u64, Gpu::Elapsed((gpu_ms * 1e6) as u64)); wet.strain() }).collect()
    };
    assert!(load(&mut wet, 30, 5., 7., 5.).iter().all(|s| *s == 0), "a 5 ms step in a 7 ms frame keeps full pace on an 11.1 ms period");
    let late = load(&mut wet, 8, 5., 9.5, 5.);
    assert!(late[..7].iter().all(|s| *s == 0) && late[7] == 1, "eight frames over 0.8 of the period engage strain: {late:?}");
    assert!(load(&mut wet, 30, 5., 7.5, 5.).iter().all(|s| *s == 1), "a frame that would pass 0.7 of the period with recovered ticks stays strained");
    let spare = load(&mut wet, 8, 5., 5.5, 5.);
    assert!(spare[..7].iter().all(|s| *s == 1) && spare[7] == 0, "eight frames with room restore full pace: {spare:?}");
    assert!(load(&mut wet, 30, 0.5, 1., 1.).iter().all(|s| *s == 0), "no load goes below zero strain");
    assert_eq!(load(&mut wet, 8, 0.5, 1., 9.5).last(), Some(&1), "render-thread time over 0.8 of the period also engages strain");
    let mut attached = crate::AttachedRenderer(Some(Box::new(WgpuRasterizer::new_native_headless(Default::default()).unwrap())));
    attached.set_display_rate(120);
    let r = attached.0.as_deref_mut().unwrap();
    assert_eq!(r.wet.display_rate(), 120, "the attached renderer forwards the display rate");
    let mut layer = paint_document(EXTENT, "timed steps");
    draw(r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    until(r, &layer, "the wash times its steps", |r| r.wet.step_costs() > 0);
}

#[test]
fn a_frame_is_judged_under_the_display_mode_it_was_submitted_in() {
    let mut wet = super::Wet::default();
    let submit = |wet: &mut super::Wet, ticket: u64, cpu_ms: u64| wet.submitted_frame(Instant::now() - Duration::from_millis(cpu_ms), Timing::Awaiting(ticket));
    submit(&mut wet, 1, 8);
    submit(&mut wet, 2, 2);
    wet.set_display_rate(120);
    wet.observe(vec![(1, Some(8_000_000))], Instant::now());
    assert_eq!(wet.budget(), 13, "an 8 ms frame submitted at 60 Hz fits its own period after the display switches to 120 Hz");
    for _ in 0..7 { wet.timed(9_000_000, Gpu::Elapsed(9_000_000)); }
    wet.observe(vec![(2, Some(15_000_000))], Instant::now());
    assert_eq!(wet.strain(), 0, "a late frame submitted at 60 Hz does not complete eight late frames at 120 Hz");
}

#[test]
fn a_discarded_frame_keeps_the_rate_its_turn_chose() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "discarded frame");
    idle(&mut r, &layer);
    let period = 1_000_000_000 / 60;
    for _ in 0..7 { r.wet.timed(0, Gpu::Elapsed(period)); }
    r.wet.submitted_frame(Instant::now(), Timing::Elapsed(Some(period)));
    r.test.discard_frame = true;
    submit_ready(&mut r, packet(layer.scene(), EXTENT)).unwrap();
    assert!(!r.test.discard_frame, "the frame's encoder is dropped");
    assert_eq!(r.wet.strain(), 1, "the eighth late frame engages strain although the next frame is discarded");
}

#[test]
fn a_mode_change_mid_flow_preserves_paper_time_and_growth_phase() {
    let mut wet = super::Wet::default();
    wet.set_display_rate(120);
    wet.timeline_mut().start(0);
    for frame in 1..=6 {
        let timeline = wet.timeline_mut();
        for _ in 0..timeline.due(frame * 8_333_334) { timeline.advance(); }
    }
    let before = *wet.timeline_mut();
    wet.set_display_rate(60);
    let after = *wet.timeline_mut();
    assert_eq!(after, before, "display-rate switches keep the fixed 60 Hz clock, paper time and growth phase");
    wet.set_display_rate(30);
    assert_eq!(*wet.timeline_mut(), before);
    wet.set_display_rate(120);
    assert_eq!(*wet.timeline_mut(), before);
    assert_eq!(after.next_due(), before.seal().map(|seal| seal + 16_666_667));
    for _ in 0..8 { wet.timed(9_000_000, Gpu::Elapsed(9_000_000)); }
    assert_eq!(wet.strain(), 1, "strain engages at 120 Hz");
    let strains: Vec<_> = (0..8).map(|_| { wet.stepped(500_000); wet.timed(1_000_000, Gpu::Elapsed(1_000_000)); wet.strain() }).collect();
    assert_eq!(strains[7], 0, "eight spare frames restore full pace: {strains:?}");
}

#[test]
fn steady_flow_frames_create_no_bind_groups_or_textures() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "steady flow");
    draw(&mut r, &mut layer, wash(), 1, blue([256., 256.], 60.), false);
    let target = target(&layer);
    let frames = |r: &mut WgpuRasterizer, count: usize| for _ in 0..count { std::thread::sleep(Duration::from_millis(16)); idle(r, &layer); };
    frames(&mut r, 20);
    let (before, writes, tiles, kept) = (crate::test_support::PassCounts::snapshot(), r.wet.writes(), r.wet.target(target).unwrap().layer.tiles().count(), groups(&r, target));
    frames(&mut r, 60);
    let created = crate::test_support::PassCounts::snapshot().delta(before);
    let wet = r.wet.target(target).unwrap();
    assert!(r.wet.writes() > writes && !wet.frozen && wet.layer.tiles().count() == tiles, "the wash keeps flowing over the same tiles");
    let first_used = groups(&r, target).difference(&kept).count() as u64;
    assert_eq!((created.bind_groups, created.textures), (first_used, 0), "60 steady flow frames create no textures and rebuild no bind groups");
}

#[test]
fn a_display_rate_switch_keeps_the_steps_bind_groups() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "rate switch");
    draw(&mut r, &mut layer, wash(), 1, blue([256., 256.], 60.), false);
    let target = target(&layer);
    let frame = |r: &mut WgpuRasterizer| { std::thread::sleep(Duration::from_millis(16)); idle(r, &layer); };
    for _ in 0..20 { frame(&mut r); }
    let (before, kept) = (crate::test_support::PassCounts::snapshot(), groups(&r, target));
    r.wet.set_display_rate(120);
    for _ in 0..10 { frame(&mut r); }
    r.wet.set_display_rate(30);
    for _ in 0..10 { frame(&mut r); }
    let first_used = groups(&r, target).difference(&kept).count() as u64;
    assert_eq!(crate::test_support::PassCounts::snapshot().delta(before).bind_groups, first_used,
        "display rate switches rebuild no step bind groups");
}

fn settled_wash(r: &mut WgpuRasterizer, name: &str, mode: LayerColorMode) -> (Document, SourceTarget) {
    let mut layer = paint_document(EXTENT, name);
    paint_mut(&mut layer).color_mode = mode;
    draw(r, &mut layer, drying(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    until(r, &layer, "the wash settles", |r| settled(r, target));
    (layer, target)
}

fn step_with_in(r: &mut WgpuRasterizer, layer: &Document, extent: [u32; 2], target: SourceTarget, sampled: bool, change: impl Fn([u32; 2]) -> (f32, u32)) {
    r.wet.advance(target, 1);
    if sampled { r.wet.sample(target, change); }
    idle_in(r, layer, extent);
}

fn step_with(r: &mut WgpuRasterizer, layer: &Document, target: SourceTarget, sampled: bool, change: impl Fn([u32; 2]) -> (f32, u32)) {
    step_with_in(r, layer, EXTENT, target, sampled, change);
}

fn only(tile: [u32; 2], change: f32, borders: u32) -> impl Fn([u32; 2]) -> (f32, u32) { move |at| if at == tile { (change, borders) } else { (0., 0) } }

fn written(r: &WgpuRasterizer, target: SourceTarget, tile: [u32; 2]) -> bool { r.wet.target(target).unwrap().current(tile) }

#[test]
fn a_tile_changed_below_epsilon_is_skipped_and_written_within_the_staleness_cap() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (layer, target) = settled_wash(&mut r, "sub-epsilon change", LayerColorMode::FullColor);
    let tile = [0, 0];
    step_with(&mut r, &layer, target, true, only(tile, EPSILON, 0));
    assert!(written(&r, target, tile), "a change of epsilon is written in its frame");
    let frames: Vec<bool> = (0..STALEST).map(|_| { step_with(&mut r, &layer, target, true, only(tile, EPSILON / 64., 0)); written(&r, target, tile) }).collect();
    assert!(!frames[0] && frames.contains(&true), "a change below epsilon waits and is written within the cap: {frames:?}");
}

#[test]
fn a_faint_due_tile_is_written_eight_frames_after_it_falls_due_while_strong_tiles_fill_every_budget() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(WIDE, "faint tile");
    let points: Vec<_> = (0..40).map(|i| [128. + 256. * (i % 8) as f32, 128. + 256. * (i / 8) as f32]).collect();
    let (dabs, stroke) = trail(&layer, 1, &points, 60.);
    submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &[DabBatch { style: drying(), ..stroke }], ..packet(layer.scene(), WIDE) }).unwrap();
    let (target, faint) = (target(&layer), [0, 0]);
    until_in(&mut r, &layer, WIDE, "the wash settles", |r| settled(r, target));
    let reader = r.wet.lease([target]);
    step_with_in(&mut r, &layer, WIDE, target, true, only(faint, EPSILON, 0));
    drop(reader);
    let frames: Vec<bool> = (0..4 * STALEST).map(|_| {
        let writes = r.wet.writes();
        step_with_in(&mut r, &layer, WIDE, target, true, |tile| if tile == faint { (EPSILON, 0) } else { (1., 0) });
        assert_eq!(r.wet.writes() - writes, r.wet.budget() as u64, "the strong tiles fill whatever budget the frame planned");
        written(&r, target, faint)
    }).collect();
    let first = frames.iter().position(|written| *written);
    assert!(first.is_some_and(|frame| frame < STALEST as usize), "nothing overdue is ahead of the faint tile, so it is written within eight frames of falling due: {frames:?}");
}

#[test]
fn a_change_at_a_tile_border_writes_the_neighbour_it_reaches() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (layer, target) = settled_wash(&mut r, "border change", LayerColorMode::FullColor);
    step_with(&mut r, &layer, target, true, |_| (EPSILON, 0));
    step_with(&mut r, &layer, target, true, only([0, 0], EPSILON, 1));
    assert!(written(&r, target, [0, 0]) && written(&r, target, [1, 0]), "the east border flag writes the east neighbour");
    assert!(!written(&r, target, [0, 1]) && !written(&r, target, [1, 1]), "unflagged neighbours wait");
}

#[test]
fn steps_not_yet_sampled_count_toward_a_tiles_change() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (layer, target) = settled_wash(&mut r, "unsampled steps", LayerColorMode::FullColor);
    let tile = [0, 0];
    step_with(&mut r, &layer, target, true, only(tile, EPSILON, 0));
    step_with(&mut r, &layer, target, true, only(tile, EPSILON / 2., 0));
    assert!(!written(&r, target, tile), "half of epsilon waits");
    step_with(&mut r, &layer, target, false, only(tile, 0., 0));
    assert!(written(&r, target, tile), "an unsampled step counts at the tile's last sampled rate");
}

#[test]
fn a_capture_after_skipped_writes_saves_the_exact_projection() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (mut layer, target) = settled_wash(&mut r, "capture after skips", LayerColorMode::FullColor);
    step_with(&mut r, &layer, target, true, only([0, 0], EPSILON, 0));
    step_with(&mut r, &layer, target, true, only([0, 0], EPSILON / 64., 0));
    assert!(!written(&r, target, [0, 0]), "the gate skips a change below epsilon");
    paint_mut(&mut layer).raster = RasterRevision::pending();
    let root = paint(&layer).raster.clone();
    idle(&mut r, &layer);
    assert!(r.wet.flushed(target, &root) && stale(&r, target) == 0, "the capture writes every tile at the projection");
    holds_its_wash(&layer, EXTENT, &wet_pixels(&r, target));
}

#[test]
fn a_two_tone_layer_writes_every_changed_tile() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (layer, target) = settled_wash(&mut r, "two-tone changes", LayerColorMode::TwoTone);
    for _ in 0..8 { r.wet.timed(1_000_000_000, Gpu::Missing); }
    let (budget, tiles) = (r.wet.budget() as u64, r.wet.target(target).unwrap().layer.tiles().count() as u64);
    assert!(tiles > budget, "late frames leave fewer writes than the wash has tiles");
    step_with(&mut r, &layer, target, true, only([0, 0], EPSILON / 64., 0));
    let mut frames = 1;
    while stale(&r, target) > 0 && frames < STALEST { idle(&mut r, &layer); frames += 1; }
    assert_eq!(stale(&r, target), 0, "a two-tone wash writes every tile its step changed");
    assert!(frames <= tiles.div_ceil(budget), "it writes them as its budget allows, not at the staleness cap: {frames} frames");
}

#[test]
fn a_capture_writes_every_tile_before_it_reads_the_layer_and_later_steps_leave_its_root() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(WIDE, "captured wash");
    let (target, _) = wide_wash(&mut r, &layer);
    std::thread::sleep(Duration::from_millis(40));
    idle_in(&mut r, &layer, WIDE);
    assert!(stale(&r, target) > 0, "the paced wash lags");
    paint_mut(&mut layer).raster = RasterRevision::pending();
    let root = paint(&layer).raster.clone();
    idle_in(&mut r, &layer, WIDE);
    assert_eq!(stale(&r, target), 0, "the frame carrying the pending root writes every tile first");
    assert!(r.wet.flushed(target, &root), "the capture is recorded");
    let captured = wet_pixels(&r, target);
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(20));
        idle_in(&mut r, &layer, WIDE);
    }
    assert!(r.wet.target(target).is_some_and(|wet| !wet.frozen), "the wash keeps flowing after its capture");
    holds_its_wash(&layer, WIDE, &captured);
}

#[test]
fn a_lifted_wash_shows_its_capture_before_the_comparisons_read_back_and_save_and_redo_show_the_same_pixels() {
    use crate::scene::scale::tests::display_pixels;
    let bits = |pixels: Vec<[f32; 4]>| pixels.into_iter().map(|pixel| pixel.map(f32::to_bits)).collect::<Vec<_>>();
    let differing = |a: &[[u32; 4]], b: &[[u32; 4]]| a.len().abs_diff(b.len()) + a.iter().zip(b).filter(|(a, b)| a != b).count();
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "lifted wash");
    let before = layer.clone();
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let reading = r.prioritize_raster_presentation();
    draw(&mut r, &mut layer, wash(), 1, blue([300., 260.], 60.), true);
    let captured = paint(&layer).raster.try_data().unwrap().unwrap();
    assert!(captured.tiles.values().all(|tile| tile.try_backing().is_none() && tile.content_version().resolved().is_none()),
        "the capture's comparisons are still reading back");
    let shown = bits(display_pixels(&r));
    drop(reading);
    let mut reopened = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let saved = crate::layer_tests::erase::saved(&layer).unwrap();
    crate::test_support::submit_settled(&mut reopened, packet(saved.scene(), EXTENT));
    assert_eq!(differing(&bits(display_pixels(&reopened)), &shown), 0, "the capture frame shows the pixels Save reopens");
    let target = target(&layer);
    for revision in [&before, &layer] {
        crate::test_support::submit_settled(&mut r, FramePacket { restore_rasters: &[(target, paint(revision).raster.clone())], ..packet(revision.scene(), EXTENT) });
    }
    assert_eq!(differing(&bits(display_pixels(&r)), &shown), 0, "the capture frame shows the pixels Redo restores");
}

#[test]
fn a_nonfinal_slice_injects_but_leaves_steps_and_the_capture_to_the_final_slice() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "sliced capture");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(40));
    paint_mut(&mut layer).raster = RasterRevision::pending();
    let root = paint(&layer).raster.clone();
    let projection = r.wet.target(target).unwrap().projection;
    submit_ready(&mut r, FramePacket { commit_rasters: false, composite_all: false, ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(!r.wet.flushed(target, &root), "a nonfinal slice flushes nothing");
    assert_eq!(r.wet.target(target).unwrap().projection, projection, "a nonfinal slice runs no step");
    idle(&mut r, &layer);
    assert!(r.wet.flushed(target, &root) && stale(&r, target) == 0, "the final slice flushes the wash");
}

#[test]
fn a_settlement_continuation_does_no_wet_work() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "settling");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(40));
    paint_mut(&mut layer).raster = RasterRevision::pending();
    let root = paint(&layer).raster.clone();
    let contact = blue([300., 300.], 20.);
    let stroke = DabBatch { stroke_start: false, first_stroke_dab: 1, ..stroke_of(&layer, wash(), 1, &contact) };
    let frame = FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), EXTENT) };
    let plan = r.plan_wet(frame, true);
    assert!(plan.ops.is_empty() && plan.writes.is_empty() && plan.outputs.is_empty(), "a continuation plans no injection, step or flush");
    let (projection, written) = (r.wet.target(target).unwrap().projection, r.wet.writes());
    r.wet_plan = plan;
    r.submit_frame(frame, None, true, Instant::now()).unwrap();
    let wet = r.wet.target(target).unwrap();
    assert!(wet.projection == projection && r.wet.watermark(target).is_some_and(|mark| mark.accepted == 1) && r.wet.writes() == written && !r.wet.flushed(target, &root),
        "a continuation leaves the wash and the layer as the producing frame fixed them");
}

#[test]
fn a_display_reset_keeps_the_wash_and_rewrites_it_in_the_reset_frame() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "reset wash");
    let target = target(&layer);
    let (first, later) = (blue([200., 200.], 60.), blue([410., 200.], 30.));
    let start = DabBatch { stroke_end: false, ..stroke_of(&layer, drying(), 1, &first) };
    let continuing = |dab: &layer_render::Dab, at: u32, ordinal: u64| DabBatch { stroke_start: false, stroke_end: false, first_dab: at, first_stroke_dab: ordinal, ..stroke_of(&layer, drying(), 1, dab) };
    submit_ready(&mut r, FramePacket { dabs: &[first], dab_batches: std::slice::from_ref(&start), ..packet(layer.scene(), EXTENT) }).unwrap();
    until(&mut r, &layer, "the wash freezes and catches up", |r| settled(r, target));
    let (session, settled) = (r.wet.target(target).unwrap().session, wet_pixels(&r, target));
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.target(target).is_some_and(|wet| wet.session == session), "a display reset keeps the wash");
    assert_eq!(stale(&r, target), 0, "the reset frame rewrites every wash tile");
    for (tile, pixels) in &settled { assert!(difference(&live_pixels(&r, target, *tile), pixels) == 0., "tile {tile:?} is the wash again after the reset"); }
    assert!(shown(&mut r, [200, 200])[3] > 0., "the reset frame composes the rewritten wash");
    let replay = [start.clone(), continuing(&later, 1, 1)];
    submit_ready(&mut r, FramePacket { dabs: &[first, later], dab_batches: &replay, reset_layers: true, ..packet(layer.scene(), EXTENT) }).unwrap();
    assert_eq!(r.wet.watermark(target).map(|mark| mark.accepted), Some(2), "the replay injects only its fresh dab");
    assert!(at(&live_pixels(&r, target, [1, 0]), [410, 200])[3] > 0., "the stroke continues after a display reset");
}

#[test]
fn a_document_resize_rewrites_a_surviving_wash_in_its_frame() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "resized wash");
    let target = target(&layer);
    let contact = blue([200., 200.], 60.);
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[stroke_of(&layer, drying(), 1, &contact)], ..packet(layer.scene(), EXTENT) }).unwrap();
    until(&mut r, &layer, "the wash freezes and catches up", |r| settled(r, target));
    let (session, settled) = (r.wet.target(target).unwrap().session, wet_pixels(&r, target));
    idle_in(&mut r, &layer, [768, 512]);
    assert!(r.wet.target(target).is_some_and(|wet| wet.session == session) && stale(&r, target) == 0, "a wash on a layer that keeps its size survives the resize");
    for (tile, pixels) in &settled { assert!(difference(&live_pixels(&r, target, *tile), pixels) == 0., "tile {tile:?} is the wash again after the resize clears the pages"); }
}

#[test]
fn an_explicit_restore_drops_the_wash_and_a_resubmitted_stroke_starts_a_new_one() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "restored wash");
    let target = target(&layer);
    let first = blue([200., 200.], 60.);
    let start = stroke_of(&layer, wash(), 1, &first);
    submit_ready(&mut r, FramePacket { dabs: &[first], dab_batches: std::slice::from_ref(&start), ..packet(layer.scene(), EXTENT) }).unwrap();
    let session = r.wet.target(target).unwrap().session;
    let mut once = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_ready(&mut once, FramePacket { dabs: &[first], dab_batches: std::slice::from_ref(&start), ..packet(layer.scene(), EXTENT) }).unwrap();
    let single = wet_pixels(&once, target);
    let root = paint(&layer).raster.clone();
    submit_ready(&mut r, FramePacket { dabs: &[first], dab_batches: std::slice::from_ref(&start), restore_rasters: &[(target, root.clone())], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.target(target).is_some_and(|wet| wet.session != session), "a restore with its resubmitted stroke restarts the wash");
    assert!(single.iter().all(|(tile, pixels)| difference(&live_pixels(&r, target, *tile), pixels) < 0.02), "the resubmitted dab is injected once");
    r.wet_status();
    submit_ready(&mut r, FramePacket { restore_rasters: &[(target, root)], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.target(target).is_none(), "an explicit restore drops the wash");
    assert_eq!(r.wet_status().dropped, vec![(target, StrokeId(1))], "the drop is reported");
    assert!(live_pixels(&r, target, [0, 0]).iter().all(|pixel| pixel[3] == 0.), "the restore brings back the layer without the wash");
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    assert!(live_pixels(&r, target, [0, 0]).iter().all(|pixel| pixel[3] == 0.), "the dropped wash never writes again");
}

#[test]
fn the_handoff_capture_ends_the_wash_and_a_later_writer_keeps_its_pixels() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "handed off");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    hand_off(&mut r, &mut layer);
    idle(&mut r, &layer);
    assert!(r.wet.target(target).is_some_and(|wet| wet.ended) && stale(&r, target) == 0, "the handoff capture flushes and ends the wash");
    let handed = wet_pixels(&r, target);
    let red = [1., 0., 0., 1.];
    draw(&mut r, &mut layer, dry(), 2, ink([230., 200.], 12., red), true);
    for _ in 0..4 {
        std::thread::sleep(Duration::from_millis(20));
        idle(&mut r, &layer);
    }
    let live = live_pixels(&r, target, [0, 0]);
    assert!(difference(&[at(&live, [230, 200])], &[red]) <= STORED, "no wash write follows the writer");
    assert!(difference(&[at(&live, [170, 200])], &[at(&handed[&[0, 0]], [170, 200])]) == 0., "the ended wash stays as it was handed off");
    assert!(r.wet_status().unowned.is_empty(), "a handed-off writer is owned");
    backed(&layer);
    until(&mut r, &layer, "the published handoff drops the wash", |r| r.wet.target(target).is_none());
    let mut fresh = reopened(&layer);
    assert!(difference(&stored_pixels(&mut fresh, target, [0, 0]), &live) <= STORED, "the writer's root holds the wash and its stroke");
}

#[test]
fn foreign_writes_are_planned_as_backstops_before_they_write() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "backstop plan");
    let contact = blue([200., 200.], 60.);
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[stroke_of(&layer, wash(), 1, &contact)], ..packet(layer.scene(), EXTENT) }).unwrap();
    let target = target(&layer);
    let owned: Vec<_> = r.wet.target(target).unwrap().layer.tiles().map(|tile| (target, tile)).collect();
    let red = ink([230., 200.], 12., [1., 0., 0., 1.]);
    let mut locked = wash();
    locked.alpha_locked = true;
    let prediction = DabBatch { kind: layer_render::DabBatchKind::Preview, stroke_end: false, ..stroke_of(&layer, dry(), 3, &red) };
    for (name, foreign, backstop) in [("a Dry stroke", stroke_of(&layer, dry(), 2, &red), true), ("a differently locked wash", stroke_of(&layer, locked, 2, &red), true),
        ("a prediction", prediction, false), ("another wash stroke", stroke_of(&layer, wash(), 2, &red), false)] {
        let batches = [stroke_of(&layer, dry(), 9, &red), foreign];
        let mut other = batches[0].clone();
        other.target = SourceTarget::Coverage(layer_core::authored::CoverageHandle::from_index(5));
        let batches = [other, batches[1].clone()];
        let plan = r.plan_wet(FramePacket { dabs: &[red], dab_batches: &batches, ..packet(layer.scene(), EXTENT) }, false);
        let planned = plan.ops.iter().find_map(|(at, op)| matches!(op, super::Op::Backstop(t) if *t == target).then_some(*at));
        assert_eq!(planned, backstop.then_some(1), "{name}: the backstop sits at its write");
        if backstop { assert!(owned.iter().all(|key| plan.outputs.contains(key)), "{name}: the flush before the write is admitted"); }
    }
    let operation = DabBatch { kind: layer_render::DabBatchKind::RasterOperation(0), ..stroke_of(&layer, dry(), 4, &red) };
    let plan = r.plan_wet(FramePacket { dabs: &[], dab_batches: &[operation], ..packet(layer.scene(), EXTENT) }, false);
    assert!(plan.ops.iter().any(|(at, op)| *at == 0 && matches!(op, super::Op::Backstop(t) if *t == target)), "a raster operation is foreign");
}

#[test]
fn a_failed_handoff_capture_releases_its_ended_wash() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "failed handoff");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    let root = RasterRevision::pending();
    r.end_wash(target, root.identity());
    r.wet.capture(target, &root);
    assert!(r.wet.target(target).is_some_and(|wet| wet.ended), "the handoff capture ends the wash");
    r.wet_status();
    root.publish(Err("refused".into())).unwrap();
    r.receive_wet();
    assert!(r.wet.target(target).is_none(), "a failed handoff capture releases the wash it ended");
    assert_eq!(r.wet_status().dropped, vec![(target, StrokeId(1))], "the release is reported");
}

#[test]
#[cfg_attr(debug_assertions, should_panic(expected = "before its wash was handed off"))]
fn an_unannounced_writer_flushes_drops_and_disowns_the_wash() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "backstop");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    let red = [1., 0., 0., 1.];
    draw(&mut r, &mut layer, dry(), 2, ink([230., 200.], 12., red), true);
    assert!(r.wet.target(target).is_none(), "the backstop drops the wash");
    let status = r.wet_status();
    assert!(status.unowned == vec![target] && status.dropped == vec![(target, StrokeId(1))], "the backstop reports the unowned target: {status:?}");
    let live = live_pixels(&r, target, [0, 0]);
    assert!(at(&live, [170, 200])[3] > 0. && difference(&[at(&live, [230, 200])], &[red]) <= STORED, "the wash is flushed under the writer");
    let mut fresh = reopened(&layer);
    assert!(difference(&stored_pixels(&mut fresh, target, [0, 0]), &live) <= STORED, "the writer's root holds both");
}

#[test]
#[cfg_attr(debug_assertions, should_panic(expected = "before its wash was handed off"))]
fn a_root_replaced_under_a_live_wash_disowns_it() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "replaced under a wash");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    use layer_core::raster::{RasterData, RasterTile, TileBlob, TileKey, TILE_SIZE};
    let descriptor = layer.composition().color.paint_descriptor();
    let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![0; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
    let replaced = |at| RasterRevision::backed(RasterData { tiles: [(TileKey { plane: RasterPlane::Color, coordinate: at }, tile.clone())].into(), watercolor: None });
    paint_mut(&mut layer).raster = replaced([1, 0]);
    submit_ready(&mut r, FramePacket { reset_layers: true, ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.target(target).is_none() && r.wet_status().unowned.is_empty(), "a rebuild to an older root, as failed-root recovery makes, drops the wash silently");
    draw(&mut r, &mut layer, wash(), 2, blue([200., 200.], 60.), false);
    paint_mut(&mut layer).raster = replaced([1, 1]);
    idle(&mut r, &layer);
    assert!(r.wet.target(target).is_none(), "the replaced root drops the wash");
    let status = r.wet_status();
    assert!(status.unowned == vec![target] && status.dropped == vec![(target, StrokeId(2))], "a replacement that was never handed off is refused: {status:?}");
    assert!(r.wet.watermark(target).is_some_and(|mark| mark.closed), "the disowned stroke cannot be extended");
}

#[test]
fn watermarks_skip_replays_and_reject_gaps_extensions_after_an_end_and_older_strokes() {
    let layer = paint_document(EXTENT, "watermarks");
    let contact = blue([200., 200.], 60.);
    let at = |stroke: u64, first: u64, count: u32, end: bool| DabBatch { stroke_id: StrokeId(stroke), first_stroke_dab: first, dab_count: count, stroke_end: end,
        ..stroke_of(&layer, wash(), stroke, &contact) };
    let (skip, mark) = Watermark::admit(None, &at(4, 0, 3, false)).unwrap();
    assert_eq!((skip, mark.accepted, mark.closed), (0, 3, false));
    assert_eq!(Watermark::admit(Some(mark), &at(4, 0, 2, false)).unwrap(), (2, mark), "a shorter replay injects nothing");
    assert_eq!(Watermark::admit(Some(mark), &at(4, 1, 4, false)).unwrap().0, 2, "a replay injects only its new suffix");
    assert!(Watermark::admit(Some(mark), &at(4, 4, 1, false)).is_err(), "a gap is rejected");
    let (_, ended) = Watermark::admit(Some(mark), &at(4, 3, 0, true)).unwrap();
    assert!(ended.closed && ended.accepted == 3);
    assert_eq!(Watermark::admit(Some(ended), &at(4, 2, 1, true)).unwrap(), (1, ended), "a repeated end is a no-op");
    assert!(Watermark::admit(Some(ended), &at(4, 3, 1, false)).is_err(), "an ended stroke cannot be extended");
    assert_eq!(Watermark::admit(Some(ended), &at(3, 0, 5, false)).unwrap(), (5, ended), "an older stroke injects nothing");
    assert_eq!(Watermark::admit(Some(ended), &at(5, 0, 2, false)).unwrap().1.accepted, 2, "a new stroke starts its own watermark");
    assert!(Watermark::admit(Some(ended), &at(5, 1, 2, false)).is_err(), "a new stroke cannot start past its first dab");
}

#[test]
fn a_new_generation_takes_a_replay_from_zero_and_an_ended_wash_takes_no_extension() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "generations");
    let target = target(&layer);
    let contact = blue([200., 200.], 60.);
    draw(&mut r, &mut layer, wash(), 1, contact, false);
    hand_off(&mut r, &mut layer);
    idle(&mut r, &layer);
    backed(&layer);
    until(&mut r, &layer, "the handed-off wash drops", |r| r.wet.target(target).is_none());
    assert!(r.wet.watermark(target).is_some_and(|mark| mark.closed), "dropping the wash closes its generation");
    let more = blue([300., 300.], 20.);
    let extension = DabBatch { stroke_start: false, first_stroke_dab: 1, ..stroke_of(&layer, wash(), 1, &more) };
    assert!(r.submit(FramePacket { dabs: &[more], dab_batches: &[extension], ..packet(layer.scene(), EXTENT) }).is_err(), "a closed generation rejects an extension");
    let root = paint(&layer).raster.clone();
    let replay = stroke_of(&layer, wash(), 1, &contact);
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[replay], restore_rasters: &[(target, root)], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.target(target).is_some() && r.wet.watermark(target).is_some_and(|mark| mark.stroke == StrokeId(1) && mark.accepted == 1),
        "an explicit restore starts a new generation that takes the replay from zero");
}

#[test]
fn a_replay_with_nothing_new_neither_disowns_a_newer_wash_nor_closes_an_ended_one() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "empty replays");
    let target = target(&layer);
    let (old, new) = (blue([200., 200.], 60.), blue([300., 300.], 30.));
    draw(&mut r, &mut layer, wash(), 1, old, false);
    r.wet.target_mut(target).unwrap().ended = true;
    let mut locked = wash();
    locked.alpha_locked = true;
    draw(&mut r, &mut layer, locked.clone(), 2, new, false);
    let planned = |r: &WgpuRasterizer, replay: &DabBatch, dab: layer_render::Dab| r.plan_wet(FramePacket { dabs: &[dab], dab_batches: std::slice::from_ref(replay), ..packet(layer.scene(), EXTENT) }, false)
        .ops.iter().filter(|(_, op)| matches!(op, super::Op::Backstop(_) | super::Op::Close(_))).count();
    assert_eq!(planned(&r, &stroke_of(&layer, wash(), 1, &old), old), 0, "an older stroke in another context leaves the newer wash its layer");
    r.wet.target_mut(target).unwrap().ended = true;
    let replay = stroke_of(&layer, locked, 2, &new);
    assert_eq!(planned(&r, &replay, new), 0, "a replay of the ended stroke leaves it awaiting its capture");
    submit_ready(&mut r, FramePacket { dabs: &[new], dab_batches: std::slice::from_ref(&replay), ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.target(target).is_some_and(|wet| wet.ended && wet.stroke == StrokeId(2)) && r.wet_status().unowned.is_empty(), "the ended wash is kept");
}

#[test]
fn discarded_frames_leave_the_wash_its_writes_and_its_capture_as_they_were() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "discarded frames");
    let contact = blue([200., 200.], 60.);
    let stroke = stroke_of(&layer, wash(), 1, &contact);
    r.test.discard_frame = true;
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(!r.test.discard_frame, "the painted frame was dropped");
    let target = target(&layer);
    assert!(r.wet.targets().is_empty() && r.wet.watermark(target).is_none(), "a dropped frame starts no wash");
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), EXTENT) }).unwrap();
    let mut once = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    submit_ready(&mut once, FramePacket { dabs: &[contact], dab_batches: &[stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(wet_pixels(&r, target) == wet_pixels(&once, target), "the resubmitted stroke matches a single injection");

    let before = r.wet.target(target).unwrap().clone();
    std::thread::sleep(Duration::from_millis(40));
    r.test.discard_frame = true;
    idle(&mut r, &layer);
    assert!(!r.test.discard_frame, "the stepping frame was dropped");
    let after = r.wet.target(target).unwrap();
    assert!(after.projection == before.projection && after.written == before.written, "a dropped step leaves the projection and its writes as they were");

    paint_mut(&mut layer).raster = RasterRevision::pending();
    let root = paint(&layer).raster.clone();
    r.test.discard_frame = true;
    idle(&mut r, &layer);
    assert!(!r.wet.flushed(target, &root), "a dropped capture frame records no capture");
    paint_mut(&mut layer).raster = RasterRevision::pending();
    let retry = paint(&layer).raster.clone();
    idle(&mut r, &layer);
    assert!(r.wet.flushed(target, &retry) && stale(&r, target) == 0, "the next frame carrying a pending root flushes it");
}

#[test]
fn a_wash_pins_its_live_pages_after_its_capture_and_releases_them_when_dropped() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "pinned pages");
    draw(&mut r, &mut layer, drying(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    until(&mut r, &layer, "the wash freezes and catches up", |r| settled(r, target));
    paint_mut(&mut layer).raster = RasterRevision::pending();
    idle(&mut r, &layer);
    backed(&layer);
    r.restore_preflight = None;
    let tiles: Vec<_> = r.wet.target(target).unwrap().layer.tiles().collect();
    let resident = |r: &WgpuRasterizer| r.paint_layers.iter().find(|layer| layer.id == target).unwrap().pages.iter().map(|page| page.coordinate).collect::<Vec<_>>();
    let (retired, _) = r.evict_color(u64::MAX, &[], &[]);
    assert!(tiles.iter().all(|tile| resident(&r).contains(tile)), "eviction keeps the wash's backed pages: {retired:?}", retired = retired.len());
    r.wet.forget(target);
    let (retired, _) = r.evict_color(u64::MAX, &[], &[]);
    assert!(!retired.is_empty() && tiles.iter().any(|tile| !resident(&r).contains(tile)), "a dropped wash leaves its backed pages evictable");
}

#[test]
fn a_leased_target_takes_no_paced_writes_and_fresh_ink_cancels_its_reader() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "leased wash");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    let lease = r.wet.lease([target]);
    let written = r.wet.writes();
    for _ in 0..3 {
        std::thread::sleep(Duration::from_millis(20));
        idle(&mut r, &layer);
    }
    assert!(r.wet.writes() == written && stale(&r, target) > 0, "the wash steps but leaves the leased layer alone");
    assert!(!lease.cancelled(), "paced catch-up never cancels a reader");
    let more = blue([300., 300.], 20.);
    submit_ready(&mut r, FramePacket { dabs: &[more], dab_batches: &[stroke_of(&layer, wash(), 2, &more)], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(lease.cancelled() && r.wet.writes() > written, "fresh ink writes the leased layer and cancels its reader");
    drop(lease);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(r.wet.writes() > written + 1, "released, the wash catches up");
}

#[test]
fn a_frozen_wash_reports_quiet_and_drops_after_its_capture_and_a_thawed_one_is_kept() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "settling wash");
    draw(&mut r, &mut layer, drying(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    assert_eq!(r.wet_status().wet, vec![(target, StrokeId(1))], "the wash reports its newest stroke");
    until(&mut r, &layer, "the wash freezes, catches up and stops asking for frames", |r| frozen(r, target) && !r.outstanding_terms().iter().any(|(term, _)| *term == "watercolor"));
    let status = r.wet_status();
    let [(quiet, generation)] = status.quiet[..] else { panic!("one quiet report: {:?}", status.quiet) };
    assert_eq!(quiet, target);
    assert!(r.wet_status().quiet.is_empty(), "quiet is not repeated within two seconds");
    let settled = wet_pixels(&r, target);
    paint_mut(&mut layer).raster = RasterRevision::pending();
    idle(&mut r, &layer);
    backed(&layer);
    until(&mut r, &layer, "the captured frozen wash is dropped", |r| r.wet.target(target).is_none());
    assert_eq!(r.wet_status().dropped, vec![(target, StrokeId(1))], "the drop is reported");
    assert!(r.wet_status().dropped.is_empty(), "once");
    for (tile, pixels) in &settled {
        let difference = difference(&live_pixels(&r, target, *tile), pixels);
        assert!(difference <= STORED, "tile {tile:?} keeps the frozen pixels: {difference}");
    }

    draw(&mut r, &mut layer, drying(), 2, ink([200., 200.], 60., [0.8, 0.3, 0.2, 1.]), false);
    until(&mut r, &layer, "the second wash freezes", |r| frozen(r, target));
    assert_ne!(r.wet_status().quiet.first().map(|(_, freeze)| *freeze), Some(generation), "a new freeze has a new generation");
    let thaw = ink([300., 200.], 30., [0.2, 0.8, 0.3, 1.]);
    let stroke = stroke_of(&layer, drying(), 3, &thaw);
    paint_mut(&mut layer).raster = RasterRevision::pending();
    submit_ready(&mut r, FramePacket { dabs: &[thaw], dab_batches: &[stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    backed(&layer);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(r.wet.target(target).is_some_and(|wet| !wet.frozen), "a wash thawed before its capture keeps flowing");
}

#[test]
fn a_wash_freezes_twenty_paper_seconds_after_its_last_dab() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "forced freeze");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(!frozen(&r, target), "a fresh wash flows");
    let inked = r.wet.target(target).unwrap().inked;
    let paper = r.wet.timeline_mut().paper();
    r.wet.timeline_mut().age(inked + 20 * 360 - paper - 1);
    assert!(!frozen(&r, target));
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(frozen(&r, target), "the step that reaches twenty paper seconds freezes a wet wash");
    draw(&mut r, &mut layer, wash(), 2, blue([300., 300.], 30.), false);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(!frozen(&r, target), "rewetting resets the forced freeze");
}

#[test]
fn a_dry_stroke_is_the_base_of_a_wash_painted_after_it_in_the_same_packet() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "dry then wash");
    let (wet, red) = (blue([200., 200.], 60.), ink([230., 200.], 12., [1., 0., 0., 1.]));
    let batches = [stroke_of(&layer, dry(), 1, &red), DabBatch { first_dab: 1, ..stroke_of(&layer, wash(), 2, &wet) }];
    submit_ready(&mut r, FramePacket { dabs: &[red, wet], dab_batches: &batches, ..packet(layer.scene(), EXTENT) }).unwrap();
    let pixel = at(&live_pixels(&r, target(&layer), [0, 0]), [230, 200]);
    assert!(pixel[3] > 0.99 && pixel[0] > 0.05, "the wash takes the Dry stroke as its base: {pixel:?}");
}

#[test]
fn a_prediction_on_a_wet_layer_leaves_the_wash_flowing() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "predicted over wet");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    let contact = ink([230., 200.], 12., [1.; 4]);
    let prediction = DabBatch { kind: layer_render::DabBatchKind::Preview, stroke_end: false, ..stroke_of(&layer, crate::tests::unfed_erase_style(), 2, &contact) };
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[prediction], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.target(target).is_some_and(|wet| !wet.ended) && r.wet_status().unowned.is_empty(), "a prediction is private and keeps the wash");
    let watermark = r.wet.watermark(target);
    let predicted = DabBatch { kind: layer_render::DabBatchKind::Preview, stroke_end: false, ..stroke_of(&layer, wash(), 3, &contact) };
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[predicted], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.wet.watermark(target) == watermark && r.preview_layer_id.is_none(), "a Watercolor prediction neither injects nor draws");
}

#[test]
fn a_transform_after_its_handoff_moves_the_wash_as_stored_paint_and_cancel_restores_it() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "transformed wash");
    draw(&mut r, &mut layer, wash(), 1, blue([128., 128.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    hand_off(&mut r, &mut layer);
    let still = FramePacket { composite_all: false, ..packet(layer.scene(), EXTENT) };
    crate::test_support::submit_settled(&mut r, still);
    let before = crate::scene::scale::tests::display_pixels(&r);
    let preview = layer_render::TransformPreview { transaction: 1, moving: false, target, selection: None,
        transform: layer_core::ImageTransform { placement: layer_core::LayerPlacement::from_affine(layer_core::Affine::translation(Point { x: 256., y: 0. })), ..Default::default() } };
    r.set_transform_preview(Some(&preview)).unwrap();
    crate::test_support::submit_settled(&mut r, still);
    assert!(r.wet_status().unowned.is_empty(), "the handed-off wash is not a backstop");
    let moved = crate::scene::scale::tests::display_pixels(&r);
    r.set_transform_preview(None).unwrap();
    crate::test_support::submit_settled(&mut r, still);
    let restored = difference(&crate::scene::scale::tests::display_pixels(&r), &before);
    assert!(restored <= STORED, "cancel restores the wash: {restored}");
    let mut reference = reopened(&layer);
    reference.set_transform_preview(Some(&preview)).unwrap();
    crate::test_support::submit_settled(&mut reference, FramePacket { composite_all: false, ..packet(layer.scene(), EXTENT) });
    let error = difference(&moved, &crate::scene::scale::tests::display_pixels(&reference));
    assert!(error <= STORED, "the moved wash matches its handoff root: {error}");
}

#[test]
fn a_transform_prepared_over_a_live_wash_is_not_adopted_before_the_wash_hands_off() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "prepared over a wash");
    draw(&mut r, &mut layer, wash(), 1, blue([128., 128.], 60.), false);
    let target = target(&layer);
    r.wet.target_mut(target).unwrap().ended = true;
    let preview = layer_render::TransformPreview { transaction: 1, moving: false, target, selection: None,
        transform: layer_core::ImageTransform { placement: layer_core::LayerPlacement::from_affine(layer_core::Affine::translation(Point { x: 256., y: 0. })), ..Default::default() } };
    r.set_transform_preview(Some(&preview)).unwrap();
    idle(&mut r, &layer);
    let wet = r.wet.target_mut(target).unwrap();
    (wet.ended, wet.projection) = (false, wet.projection + 1);
    assert!(stale(&r, target) > 0, "the wash has stepped past its last write");
    let transform = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage: layer_core::CoverageSnapshot::reveal_all(layer.artwork.coverage.next_handle(), EXTENT, [0; 2]),
        kind: layer_core::RasterOperationKind::Transform(preview.transform.clone()) };
    let apply = DabBatch { kind: layer_render::DabBatchKind::RasterOperation(0), dab_count: 0, damage: transform.bounds(EXTENT), ..batch(target) };
    std::sync::Arc::make_mut(&mut paint_mut(&mut layer).operations).push(transform);
    r.set_transform_preview(None).unwrap();
    let commit = FramePacket { dabs: &[], dab_batches: std::slice::from_ref(&apply), ..packet(layer.scene(), EXTENT) };
    let deadline = Instant::now() + DEADLINE;
    while !r.raster_dependencies_ready(commit, None) {
        assert!(Instant::now() < deadline, "the commit's dependencies become ready");
        r.poll_pending(commit.view).unwrap();
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!r.has_transform_commit(), "a transform prepared from a wash that still owns its layer is applied after the wash hands off, never adopted before it");
}

#[test]
fn the_bake_keeps_alpha_lock_and_the_layer_colour_mode() {
    for (name, mode, locked, base) in [("transparent", LayerColorMode::FullColor, true, None), ("partly opaque", LayerColorMode::FullColor, true, Some(128)),
        ("grayscale", LayerColorMode::Grayscale, false, None), ("two-tone", LayerColorMode::TwoTone, false, None)] {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let mut layer = paint_document(EXTENT, name);
        if let Some(alpha) = base { set_source(&mut layer, layer_core::color::source::rgba8_source(EXTENT, |_, _| [200, 200, 200, alpha])); }
        paint_mut(&mut layer).color_mode = mode;
        idle(&mut r, &layer);
        let mut style = wash();
        style.alpha_locked = locked;
        draw(&mut r, &mut layer, style, 1, ink([200., 200.], 60., [0.01, 0.01, 0.6, 1.]), false);
        let pixels: Vec<_> = wet_pixels(&r, target(&layer)).into_values().flatten().collect();
        let base = base.map_or(0., |alpha| f32::from(alpha) / 255.);
        match (mode, locked) {
            (LayerColorMode::FullColor, true) => {
                assert!(pixels.iter().all(|pixel| (pixel[3] - base).abs() < 0.003), "{name}: alpha lock keeps the layer's alpha");
                if base > 0. { assert!(pixels.iter().any(|pixel| (pixel[2] - pixel[0]).abs() > 0.01), "{name}: the wash recolours the layer"); }
            }
            (LayerColorMode::Grayscale, _) => assert!(pixels.iter().any(|pixel| pixel[3] > 0.) && pixels.iter().all(|pixel| (pixel[0] - pixel[1]).abs() < 1e-5 && (pixel[1] - pixel[2]).abs() < 1e-5), "{name}"),
            _ => assert!(pixels.iter().any(|pixel| pixel[3] > 0.) && pixels.iter().all(|pixel| [0., 1.].contains(&pixel[3]) && pixel[..3].iter().all(|c| *c == 0. || *c == pixel[3])), "{name}"),
        }
    }
}

#[test]
fn a_selection_keeps_the_wash_inside_it() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "selected wash");
    let mut style = wash();
    style.selection = Some(std::sync::Arc::new(Selection::polygon(vec![Point { x: 0., y: 0. }, Point { x: 200., y: 0. }, Point { x: 200., y: 512. }, Point { x: 0., y: 512. }]).unwrap()));
    draw(&mut r, &mut layer, style, 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    for _ in 0..8 {
        std::thread::sleep(Duration::from_millis(20));
        idle(&mut r, &layer);
    }
    let pixels = live_pixels(&r, target, [0, 0]);
    assert!(pixels.iter().enumerate().any(|(index, pixel)| index % 256 < 196 && pixel[3] > 0.), "the wash paints inside the selection");
    assert!(pixels.iter().enumerate().all(|(index, pixel)| index % 256 < 200 || pixel[3] == 0.), "no water or pigment crosses the selection edge");
}

#[test]
fn cells_with_unselected_centres_still_exchange_water() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "selection off the cell grid");
    let mut style = wash();
    style.selection = Some(std::sync::Arc::new(Selection::polygon(vec![Point { x: 199., y: 0. }, Point { x: 202., y: 0. }, Point { x: 202., y: 512. }, Point { x: 199., y: 512. }]).unwrap()));
    let mut water = ink([200., 200.], 60., [1., 1., 1., 1.]);
    water.radii = [8., 60.];
    let water_dabs = [water; 4];
    let water_stroke = DabBatch { stroke_id: StrokeId(1), style: style.clone(), dab_count: 4, damage: water.bounds(), ..batch(target(&layer)) };
    submit_ready(&mut r, FramePacket { dabs: &water_dabs, dab_batches: &[water_stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    let dye = ink([200., 150.], 8., [0.05, 0.05, 0.6, 1.]);
    let dye_dabs = [dye; 4];
    let dye_stroke = DabBatch { stroke_id: StrokeId(2), style, dab_count: 4, damage: dye.bounds(), ..batch(target(&layer)) };
    submit_ready(&mut r, FramePacket { dabs: &dye_dabs, dab_batches: &[dye_stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    let target = target(&layer);
    assert_eq!(at(&live_pixels(&r, target, [0, 0]), [200, 180])[3], 0., "the strip starts with clear water");
    until(&mut r, &layer, "pigment flows along a strip of cells whose centres are unselected", |r| at(&live_pixels(r, target, [0, 0]), [200, 180])[3] > 0.);
    let pixels = live_pixels(&r, target, [0, 0]);
    assert!(pixels.iter().enumerate().all(|(index, pixel)| (199..202).contains(&(index % 256)) || pixel[3] == 0.), "nothing leaves the selection");
}

#[test]
fn a_first_watercolor_stroke_settles_saved_wetness_and_cancel_restores_it() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "saved wetness");
    let target = target(&layer);
    submit_ready(&mut r, packet(layer.scene(), EXTENT)).unwrap();
    let watercolor = layer_core::raster::RasterWatercolor { wet_edge: 0.72, burnt_edge: 0.18, edge_width: 10. };
    paint_mut(&mut layer).raster = RasterRevision::backed(crate::layer_tests::wet_fixture::wet_raster(layer.composition().color, watercolor,
        [[0, 0], [1, 0], [0, 1], [1, 1]], [51, 77, 204, 204], 220, |x, y| (x as f32 + 0.5 - 150.).hypot(y as f32 + 0.5 - 150.) < 100.));
    let original = paint(&layer).raster.clone();
    submit_ready(&mut r, FramePacket { restore_rasters: &[(target, original.clone())], ..packet(layer.scene(), EXTENT) }).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { composite_all: false, ..packet(layer.scene(), EXTENT) });
    let before = crate::scene::scale::tests::display_pixels(&r);
    assert!(r.paint_layers[0].watercolor.is_some(), "the layer holds saved wetness");
    draw(&mut r, &mut layer, wash(), 1, ink([400., 400.], 30., [0.8, 0.3, 0.2, 1.]), true);
    assert!(r.paint_layers[0].watercolor.is_none() && r.paint_layers[0].watercolor_wetness_pages.is_empty(), "the first Watercolor stroke settles the saved wetness");
    let data = paint(&layer).raster.wait_data().unwrap();
    assert!(data.watercolor.is_none() && !data.has_plane(RasterPlane::WatercolorWetness), "the pen-up root holds the settlement");
    crate::test_support::submit_settled(&mut r, FramePacket { composite_all: true, ..packet(layer.scene(), EXTENT) });
    let after = crate::scene::scale::tests::display_pixels(&r);
    let outside = |index: usize| ((index % EXTENT[0] as usize) as f32 - 400.).hypot((index / EXTENT[0] as usize) as f32 - 400.) > 80.;
    let kept: Vec<_> = (0..before.len()).filter(|index| outside(*index)).map(|index| (before[index], after[index])).collect();
    let error = difference(&kept.iter().map(|(a, _)| *a).collect::<Vec<_>>(), &kept.iter().map(|(_, b)| *b).collect::<Vec<_>>());
    assert!(error < 1e-2, "the saved look outside the dab stays: {error}");
    paint_mut(&mut layer).raster = original.clone();
    submit_ready(&mut r, FramePacket { restore_rasters: &[(target, original)], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.paint_layers[0].watercolor.is_some() && r.wet.target(target).is_none(), "Cancel restores the saved wetness and drops the wash");
}

#[test]
fn a_discarded_settlement_keeps_the_saved_wetness_and_a_restore_with_the_first_dab_settles_it() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "discarded settlement");
    let target = target(&layer);
    submit_ready(&mut r, packet(layer.scene(), EXTENT)).unwrap();
    let watercolor = layer_core::raster::RasterWatercolor { wet_edge: 0.72, burnt_edge: 0.18, edge_width: 10. };
    paint_mut(&mut layer).raster = RasterRevision::backed(crate::layer_tests::wet_fixture::wet_raster(layer.composition().color, watercolor,
        [[0, 0], [1, 0], [0, 1], [1, 1]], [51, 77, 204, 204], 220, |x, y| (x as f32 + 0.5 - 150.).hypot(y as f32 + 0.5 - 150.) < 100.));
    let original = paint(&layer).raster.clone();
    submit_ready(&mut r, FramePacket { restore_rasters: &[(target, original.clone())], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.paint_layers[0].watercolor.is_some(), "the layer holds saved wetness");
    let contact = ink([400., 400.], 30., [0.8, 0.3, 0.2, 1.]);
    let first = stroke_of(&layer, wash(), 1, &contact);
    let frame = FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&first), ..packet(layer.scene(), EXTENT) };
    pollster::block_on(r.compilation.prepare_all([&r.pipelines.watercolor_compute.1])).unwrap();
    crate::test_support::wait_until("the settlement's other inputs are ready", || {
        r.poll_pending(frame.view).unwrap();
        match r.submission_turn(frame, None) {
            layer_render::SubmissionTurn::Ready(_) => Ok(()),
            layer_render::SubmissionTurn::Held => Err(()),
            layer_render::SubmissionTurn::Refused(_, error) => panic!("the settlement was refused: {error}"),
        }
    });
    let pipeline = (*r.pipelines.watercolor_compute.1).clone();
    let paused = r.compilation.batch();
    Arc::make_mut(&mut r.pipelines).watercolor_compute.1 = crate::deferred::Deferred::new(move || pipeline);
    let recipe = r.pipelines.watercolor_compute.1.clone();
    assert!(!recipe.ready());
    assert!(matches!(r.submission_turn(frame, None), layer_render::SubmissionTurn::Held), "the settlement waits for its cold watercolor recipe");
    assert!(crate::compile::tests::requested(&r.compilation, &recipe, crate::startup::BRUSH), "the held turn requests the settlement recipe");
    drop(paused);
    r.test.discard_frame = true;
    draw(&mut r, &mut layer, wash(), 1, contact, false);
    assert!(!r.test.discard_frame, "the settling frame was dropped");
    assert!(r.paint_layers[0].watercolor.is_some() && !r.paint_layers[0].watercolor_wetness_pages.is_empty() && r.wet.targets().is_empty(),
        "a dropped settlement keeps the saved style and wetness");
    draw(&mut r, &mut layer, wash(), 1, contact, false);
    assert!(r.paint_layers[0].watercolor.is_none() && r.paint_layers[0].watercolor_wetness_pages.is_empty(), "the resubmitted stroke settles the saved wetness");
    let stroke = stroke_of(&layer, wash(), 1, &contact);
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[stroke], restore_rasters: &[(target, original)], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(r.paint_layers[0].watercolor.is_none() && r.paint_layers[0].watercolor_wetness_pages.is_empty() && r.wet.target(target).is_some(),
        "a restore that brings saved wetness back with the first dab settles it");
}

#[test]
fn a_step_rewrites_the_allocated_neighbours_it_can_reach_before_any_readback() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "conservative pigment");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 40.), false);
    let target = target(&layer);
    assert!(r.wet.owns(target, [1, 0]) && live_pixels(&r, target, [1, 0]).iter().all(|pixel| pixel[3] == 0.), "the margin tile is allocated without pigment");
    let version = r.current_raster_version(target, RasterPlane::Color, [1, 0]).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    assert!(r.current_raster_version(target, RasterPlane::Color, [1, 0]).unwrap().matches(&version) != Some(true) && r.wet.target(target).unwrap().current([1, 0]),
        "an encoded step rewrites the reachable neighbour");
}

#[test]
fn a_restore_bringing_saved_wetness_to_a_dry_layer_plans_its_settlement_reads() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "cold saved wetness");
    let target = target(&layer);
    let watercolor = layer_core::raster::RasterWatercolor { wet_edge: 0.72, burnt_edge: 0.18, edge_width: 10. };
    let saved = RasterRevision::backed(crate::layer_tests::wet_fixture::wet_raster(layer.composition().color, watercolor,
        [[0, 0]], [51, 77, 204, 204], 220, |x, y| (x as f32 + 0.5 - 150.).hypot(y as f32 + 0.5 - 150.) < 100.));
    paint_mut(&mut layer).raster = saved.clone();
    let contact = ink([400., 400.], 30., [0.8, 0.3, 0.2, 1.]);
    let stroke = stroke_of(&layer, wash(), 1, &contact);
    let plan = r.plan_wet(FramePacket { dabs: &[contact], dab_batches: &[stroke], restore_rasters: &[(target, saved)], ..packet(layer.scene(), EXTENT) }, false);
    let settlement = plan.ops.iter().find_map(|(_, op)| match op { super::Op::Settle(settlement) => Some(settlement), _ => None }).expect("the incoming wetness is settled");
    assert_eq!(settlement.outputs().iter().copied().collect::<std::collections::BTreeSet<_>>(), [[0, 0], [0, 1], [1, 0]].into(),
        "its outputs are the wet page and the neighbours inside the drawing");
    assert!(settlement.reads().iter().all(|tile| plan.required.contains(&(target, *tile))) && settlement.reads().len() > settlement.outputs().len(),
        "the neighbour reads of every output are admitted: {:?}", settlement.reads());
}

#[test]
fn a_watercolor_eraser_still_erases() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "erased under watercolor");
    draw(&mut r, &mut layer, dry(), 1, ink([200., 200.], 100., [1.; 4]), true);
    let alpha = |r: &mut WgpuRasterizer| r.readback_srgb_rgba8().unwrap()[(200 * EXTENT[0] as usize + 200) * 4 + 3];
    let painted = alpha(&mut r);
    let eraser = DabStyle::for_brush(&layer_core::default_brush(DefaultBrushPreset::WatercolorWash), StrokeTool::Eraser);
    assert_eq!(eraser.execution, BrushExecution::Dry, "the Watercolor eraser erases like Dry");
    draw(&mut r, &mut layer, eraser, 2, ink([200., 200.], 40., [1.; 4]), true);
    assert!(r.wet.targets().is_empty(), "erasing starts no wash");
    assert!(alpha(&mut r) < painted, "the eraser removes paint");
}

#[test]
fn a_picker_and_a_region_request_lease_their_sources_until_their_results_arrive() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "read wash");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    let sample = layer_render::ColorSampleRequest { request_id: 3, source: layer_render::ColorSampleSource::Source(target), position: [200, 200],
        area: layer_render::ColorSampleArea::Average5 };
    assert!(r.start_color_sample(sample).unwrap());
    assert!(r.wet.leased(target), "a pick leases the layer it samples");
    let deadline = Instant::now() + DEADLINE;
    while r.poll_color_sample().is_none() { assert!(Instant::now() < deadline, "the pick arrives"); std::thread::sleep(Duration::from_millis(1)); }
    assert!(!r.wet.leased(target), "the arrived pick releases its lease");
    let request = layer_render::RegionRequest { fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None, enclosure: None,
        source: layer_render::RegionSource::Scene { snapshot: layer.snapshot(), scope: layer_core::SceneScope::Raw(target) },
        contiguous: true, selection: None, request_id: 4, position: [200, 200], tolerance: 0., limit: None,
        refinement: layer_render::RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false } };
    assert!(r.request_region(layer_render::RegionTask::Mask(request)).unwrap());
    assert!(r.wet.leased(target), "a region request leases its sources");
    let written = r.wet.writes();
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(r.wet.writes() == written || !r.wet.leased(target), "the wash leaves a leased layer to its reader");
    let deadline = Instant::now() + DEADLINE;
    while r.take_region().is_none() {
        assert!(Instant::now() < deadline, "the region arrives");
        std::thread::sleep(Duration::from_millis(5));
        idle(&mut r, &layer);
    }
    assert!(!r.wet.leased(target), "the delivered region releases its lease");
}

fn fill_saved_tiles(layer: &mut Document, count: usize) -> layer_core::authored::PaintHandle {
    use layer_core::raster::{RasterData, RasterTile, TileBlob, TileKey, TILE_SIZE};
    let descriptor = layer.composition().color.paint_descriptor();
    let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![0; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
    let side = layer_core::MAX_EXTENT / TILE_SIZE;
    let tiles = (0..count as u32).map(|index| (TileKey { plane: RasterPlane::Color, coordinate: [index % side, index / side] }, tile.clone())).collect();
    layer.artwork.paint.insert(layer_core::authored::PortableId::random(), layer_core::authored::PaintSource { color_mode: Default::default(),
        domain: [layer_core::MAX_EXTENT; 2], raster: RasterRevision::backed(RasterData { tiles, watercolor: None }), base: None, operations: Default::default() }).unwrap()
}

#[test]
fn growth_past_the_document_tile_limit_closes_its_link_and_keeps_the_wash() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "growth at the tile limit");
    draw(&mut r, &mut layer, wash(), 1, blue([100., 100.], 30.), false);
    let target = target(&layer);
    let held = r.wet.target(target).unwrap().layer.tiles().count();
    let room = layer_core::ProjectLimits::default().tile_capacity() - layer.saved_tiles() - held;
    let filler = fill_saved_tiles(&mut layer, room);
    let (grown, mark) = ([1, 1], r.wet.watermark(target));
    r.wet.request(target, grown);
    idle(&mut r, &layer);
    let wet = r.wet.target(target).unwrap();
    assert!(wet.layer.slot(grown).is_none() && !wet.requested().any(|tile| tile == grown), "growth past the tile limit is refused and its link closes");
    assert!(r.wet.watermark(target) == mark && at(&live_pixels(&r, target, [0, 0]), [100, 100])[3] > 0., "the refusal keeps every accepted dab");
    let source = layer.artwork.paint.get_mut(filler).unwrap();
    let mut data = (*source.raster.wait_data().unwrap()).clone();
    let last = *data.tiles.keys().next_back().unwrap();
    data.tiles.remove(&last);
    source.raster = RasterRevision::backed(data);
    r.wet.request(target, grown);
    idle(&mut r, &layer);
    assert!(r.wet.target(target).unwrap().layer.slot(grown).is_some(), "growth that fits the limit is admitted");
}

#[test]
fn growth_counts_the_native_bytes_of_every_wash_captured_with_it() {
    use layer_core::raster::{TileKey, MAX_PUBLICATION_BYTES};
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut artwork = layer_core::authored::Artwork::new(EXTENT).unwrap();
    let [(_, first), (_, second)] = ["first", "second"].map(|name| crate::test_support::add_paint(&mut artwork, name, EXTENT));
    let layer = Document::from_artwork(artwork).unwrap();
    for (id, target, center) in [(1, first, [100., 100.]), (2, second, [400., 400.])] {
        let contact = blue(center, 30.);
        let stroke = DabBatch { target, ..stroke_of(&layer, wash(), id, &contact) };
        submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    }
    let held: BTreeMap<_, std::collections::BTreeSet<_>> = [first, second].map(|target| (target, r.wet.target(target).unwrap().layer.tiles().collect())).into();
    let page = |tile| r.native_key_bytes(layer.scene(), first, TileKey { plane: RasterPlane::Color, coordinate: tile });
    let mut room = r.growth_room(packet(layer.scene(), EXTENT), &held);
    assert_eq!(MAX_PUBLICATION_BYTES - room.bytes, page([0, 0]) * held.values().map(|tiles| tiles.len() as u64).sum::<u64>(),
        "the ceiling holds the native pages of both washes, which are captured together");
    room.bytes = page([1, 1]) - 1;
    assert!(room.admits(first, held[&first].first().copied().unwrap(), page([0, 0])), "a tile already counted costs nothing more");
    assert!(!room.admits(first, [1, 1], page([1, 1])), "growth whose native page passes the ceiling is refused");
}

#[test]
fn growth_counts_the_native_bytes_of_every_output_its_frame_captures() {
    use layer_core::raster::{TileKey, MAX_PUBLICATION_BYTES};
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (mut layer, wet, other) = beside_the_wash(&mut r, "growth beside a stroke");
    let held: BTreeMap<_, std::collections::BTreeSet<_>> = [(wet, r.wet.target(wet).unwrap().layer.tiles().collect())].into();
    let SourceTarget::Paint(handle) = other else { unreachable!() };
    layer.artwork.paint.get_mut(handle).unwrap().raster = RasterRevision::pending();
    let red = ink([400., 400.], 30., [1., 0., 0., 1.]);
    let stroke = DabBatch { target: other, ..stroke_of(&layer, dry(), 2, &red) };
    let page = r.native_key_bytes(layer.scene(), wet, TileKey { plane: RasterPlane::Color, coordinate: [0, 0] });
    let room = r.growth_room(FramePacket { dabs: &[red], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), EXTENT) }, &held);
    assert_eq!(MAX_PUBLICATION_BYTES - room.bytes, page * (held[&wet].len() as u64 + 1), "the ceiling holds the new tile of a stroke captured in the same frame");
}

fn beside_the_wash(r: &mut WgpuRasterizer, name: &str) -> (Document, SourceTarget, SourceTarget) {
    let mut layer = paint_document(EXTENT, name);
    draw(r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let wet = target(&layer);
    let other = crate::layer_tests::placement::append_paint(&mut layer, "Dry", layer_core::authored::PaintSource { domain: EXTENT, color_mode: Default::default(),
        raster: Default::default(), base: None, operations: Default::default() }).1;
    idle(r, &layer);
    (layer, wet, other)
}

fn fill_reading(layer: &Document, target: SourceTarget, read: SourceTarget) -> layer_render::FillPreview {
    let rectangle = |x0: f32, x1: f32| Selection::polygon(vec![Point { x: x0, y: 0. }, Point { x: x1, y: 0. }, Point { x: x1, y: 512. }, Point { x: x0, y: 512. }]).unwrap();
    let mut coverage = layer_core::CoverageSnapshot::reveal_all(layer.artwork.coverage.next_handle(), EXTENT, [0; 2]);
    (coverage.source.default_coverage, coverage.selection) = (0., Some(rectangle(0., 256.)));
    let snapshot = layer.snapshot();
    let edges = layer_core::FillEdges { translucent_seed: false, snapshot: snapshot.clone(), position: Point { x: 240., y: 192. }, tolerance: 0., colour_on_solid: false,
        lines: vec![layer_core::FillLine { snapshot, scope: layer_core::SceneScope::Raw(read), fill_above: false }] };
    let operation = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage, kind: layer_core::RasterOperationKind::Fill {
        color: [0.1, 0.4, 0.7, 1.], texture: Default::default(), alpha_locked: false, underfill: Some(rectangle(252., 256.)), edges: Some(Box::new(edges)) } };
    layer_render::FillPreview { transaction: 1, revision: 0, target, operation }
}

#[test]
fn a_region_request_leases_only_the_layers_its_sources_read() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (layer, wet, other) = beside_the_wash(&mut r, "region beside a wash");
    let request = layer_render::RegionRequest { fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None, enclosure: None,
        source: layer_render::RegionSource::Scene { snapshot: layer.snapshot(), scope: layer_core::SceneScope::Raw(other) },
        contiguous: true, selection: None, request_id: 5, position: [200, 200], tolerance: 0., limit: None,
        refinement: layer_render::RegionRefinement { close_gaps: false, edges: layer_render::RegionEdges::Exact, smooth_edges: false } };
    assert!(r.request_region(layer_render::RegionTask::Mask(request)).unwrap());
    assert!(r.wet.leased(other) && !r.wet.leased(wet), "a region request leases the layer it reads and leaves another layer's wash flowing");
    let written = r.wet.writes();
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    assert!(r.wet.writes() > written, "the unleased wash keeps writing while the region is read");
    let deadline = Instant::now() + DEADLINE;
    while r.take_region().is_none() {
        assert!(Instant::now() < deadline, "the region arrives");
        std::thread::sleep(Duration::from_millis(5));
        idle(&mut r, &layer);
    }
}

#[test]
fn an_idle_retouch_reference_cache_leaves_its_flowing_reference_its_paced_writes() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (layer, wet, other) = beside_the_wash(&mut r, "retouch over a wash");
    let retouch = layer_core::Retouch { source: layer_core::RetouchSource::References, references: Arc::new([layer.scene().source_owner(wet).unwrap()].into()),
        ..Default::default() };
    r.prepare_retouch(Some(&layer_render::RetouchPreparation { execution: BrushExecution::Clone, target: other, retouch: retouch.clone(),
        points: vec![Point { x: 200., y: 200. }] }));
    idle(&mut r, &layer);
    assert!(r.retouch.as_ref().unwrap().pending() && r.wet.leased(wet), "a prewarm still capturing leases its references");
    until(&mut r, &layer, "the references are cached", |r| !r.retouch.as_ref().unwrap().pending());
    let written = r.wet.writes();
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    assert!(r.wet.writes() > written, "the flowing reference keeps its paced writes while the cache is idle");
    assert!(!r.wet.leased(wet), "the finished prewarm releases its lease");
    let mut style = crate::layer_tests::preset_style(DefaultBrushPreset::CloneStamp);
    style.retouch = Some(retouch);
    let contact = blue([200., 200.], 20.);
    let stroke = DabBatch { target: other, ..stroke_of(&layer, style, 9, &contact) };
    assert!(r.retouch_analyses_ready(FramePacket { dabs: &[contact], dab_batches: &[stroke], ..packet(layer.scene(), EXTENT) }));
    assert!(r.wet.leased(wet) && r.retouch.as_ref().unwrap().cached_pages() == 0, "a stroke reusing the cache after the wash wrote recaptures it under a new lease");
}

#[test]
fn a_fill_preview_leases_the_layers_its_edges_read_and_its_preflight_no_others() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (mut layer, wet, other) = beside_the_wash(&mut r, "fill beside a wash");
    let lines = crate::layer_tests::placement::append_paint(&mut layer, "Lines", layer_core::authored::PaintSource { domain: EXTENT, color_mode: Default::default(),
        raster: Default::default(), base: None, operations: Default::default() }).1;
    idle(&mut r, &layer);
    r.set_fill_preview(Some(fill_reading(&layer, other, wet)));
    assert!(r.wet.leased(wet) && r.wet.leased(other), "a fill preview leases its destination and the flowing layer its edges read");
    r.set_fill_preview(None);
    assert!(!r.wet.leased(wet) && !r.wet.leased(other), "a cleared preview releases its lease");
    r.set_fill_preview(Some(fill_reading(&layer, other, lines)));
    idle(&mut r, &layer);
    assert!(r.fill_edges_preflight.is_some() && r.wet.leased(lines) && !r.wet.leased(wet), "neither the preview nor its edge preflight leases a layer they do not read");
}

#[test]
fn a_handoff_root_requested_only_by_a_bake_is_owned_and_captured() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (mut layer, wet, other) = beside_the_wash(&mut r, "requested wash");
    let SourceTarget::Paint(washed) = wet else { unreachable!() };
    let request = |layer: &mut Document, root: &RasterRevision| {
        layer.artwork.paint.get_mut(washed).unwrap().raster = root.clone();
        let snapshot = layer.snapshot();
        let owner = layer.scene().source_owner(wet).unwrap();
        let mut artwork = layer.artwork.clone();
        let stack = artwork.compositions.get(artwork.root).unwrap().result;
        artwork.stacks.get_mut(stack).unwrap().entries.retain(|entry| *entry != owner);
        let SourceTarget::Paint(handle) = other else { unreachable!() };
        let coverage = layer_core::CoverageSnapshot::reveal_all(artwork.coverage.next_handle(), EXTENT, [0; 2]);
        artwork.paint.get_mut(handle).unwrap().operations = std::sync::Arc::new(vec![layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage,
            kind: layer_core::RasterOperationKind::Bake { scene: snapshot, scope: layer_core::SceneScope::Raw(wet), offset: Default::default() } }]);
        Document::from_artwork(artwork).unwrap()
    };
    let owned = RasterRevision::pending();
    let requested = request(&mut layer.clone(), &owned);
    assert!(requested.scene().source_owner(wet).is_none(), "the bake's snapshot is the only place that holds the wet layer");
    let frame = std::sync::Arc::new(crate::artwork::Frame::new(packet(requested.scene(), EXTENT), Default::default()));
    drop(crate::artwork::PendingFrame::new(frame, packet(requested.scene(), EXTENT).view, StrokeId(1), None));
    assert!(owned.failed(), "a dropped frame fails the requested root it owned");
    let root = RasterRevision::pending();
    r.end_wash(wet, root.identity());
    let requested = request(&mut layer, &root);
    let deadline = Instant::now() + DEADLINE;
    while root.try_data().is_none() {
        assert!(Instant::now() < deadline, "native capture publishes the requested root");
        std::thread::sleep(Duration::from_millis(5));
        idle(&mut r, &requested);
    }
    assert!(root.wait_data().is_ok() && r.wet.flushed(wet, &root), "the capture holds the flushed wash");
    until(&mut r, &requested, "the published handoff drops the wash", |r| r.wet.target(wet).is_none());
}

#[test]
fn a_frame_owns_every_pending_root_of_a_layer_and_fails_those_it_cannot_capture() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (layer, wet, other) = beside_the_wash(&mut r, "two pending roots");
    let (SourceTarget::Paint(washed), SourceTarget::Paint(handle)) = (wet, other) else { unreachable!() };
    let requesting = |roots: &[RasterRevision]| {
        let bakes = roots.iter().map(|root| {
            let mut held = layer.clone();
            held.artwork.paint.get_mut(washed).unwrap().raster = root.clone();
            layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage: layer_core::CoverageSnapshot::reveal_all(layer.artwork.coverage.next_handle(), EXTENT, [0; 2]),
                kind: layer_core::RasterOperationKind::Bake { scene: held.snapshot(), scope: layer_core::SceneScope::Raw(wet), offset: Default::default() } }
        }).collect();
        let mut artwork = layer.artwork.clone();
        artwork.paint.get_mut(handle).unwrap().operations = std::sync::Arc::new(bakes);
        Document::from_artwork(artwork).unwrap()
    };
    let owned = [RasterRevision::pending(), RasterRevision::pending()];
    let requested = requesting(&owned);
    assert!(paint(&requested).raster.try_data().is_some(), "the placed layer keeps a backed root of its own");
    let frame = std::sync::Arc::new(crate::artwork::Frame::new(packet(requested.scene(), EXTENT), Default::default()));
    drop(crate::artwork::PendingFrame::new(frame, packet(requested.scene(), EXTENT).view, StrokeId(1), None));
    assert!(owned.iter().all(RasterRevision::failed), "a dropped frame fails every pending root its snapshots request");
    let orphaned = [RasterRevision::pending(), RasterRevision::pending()];
    let requested = requesting(&orphaned);
    let _ = r.raster_dependencies_ready(packet(requested.scene(), EXTENT), None);
    assert!(orphaned.iter().all(RasterRevision::failed), "a pending root the live layer no longer holds fails instead of waiting forever");
}

#[test]
fn a_fill_preview_whose_edges_take_fresh_ink_reads_them_again() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let (mut layer, wet, other) = beside_the_wash(&mut r, "fill re-read");
    r.set_fill_preview(Some(fill_reading(&layer, other, wet)));
    until(&mut r, &layer, "the preview is shown", |r| layer_render::CanvasRenderer::fill_preview_ready(r).is_some());
    draw(&mut r, &mut layer, wash(), 2, blue([220., 220.], 20.), false);
    assert!(r.fill_lease.as_ref().is_some_and(crate::watercolor::Lease::cancelled), "fresh ink on an edge layer cancels the preview's lease");
    idle(&mut r, &layer);
    assert!(r.fill_lease.as_ref().is_some_and(|lease| !lease.cancelled()), "the preview leases its layers again");
    until(&mut r, &layer, "the preview is shown again", |r| layer_render::CanvasRenderer::fill_preview_ready(r).is_some());
}

#[test]
fn wet_admission_accounts_for_uniform_dispatch_lists() {
    let single = [256, 256];
    let layer = paint_document(single, "dispatch admission");
    let target = target(&layer);
    let contact = blue([128., 128.], 20.);
    let stroke = stroke_of(&layer, wash(), 1, &contact);
    let dispatch_lists = 3 * super::DISPATCH_BYTES as u64;
    let corrected = super::WetLayer::atlas_bytes(1) + super::wet::PAGE_BYTES;
    let old = corrected - dispatch_lists;

    let try_reserve = |room: u64| {
        let mut r = crate::memory::memory_tests::renderer(
            layer.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() },
        ).unwrap();
        let _display = r.scene_tiers.display.charge(r.scene_tiers.display.limit().saturating_sub(r.scene_tiers.display.used()));
        r.publish_memory();
        r.factory.memory_budget().flush_reports();
        r.refresh_memory_limits();
        let available = r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let _hold = r.raster_tiers.paint.charge(available.saturating_sub(room));
        assert_eq!(r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used()), room);
        let frame = FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), single) };
        r.wet_plan = r.plan_wet(frame, false);
        assert_eq!(r.wet_plan.bytes, corrected);
        r.reserve_wet()
    };

    assert!(!try_reserve(old), "the old one-tile limit without all three 16 KiB dispatch lists must be refused");
    assert!(try_reserve(corrected), "the corrected one-tile limit including all three 16 KiB dispatch lists must be admitted");

    let mut tight = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let available = tight.raster_tiers.raster.limit().saturating_sub(tight.raster_tiers.raster.used());
    let _hold = tight.raster_tiers.paint.charge(available.saturating_sub(corrected + super::wet::PAGE_BYTES));
    assert_eq!(tight.raster_tiers.raster.limit().saturating_sub(tight.raster_tiers.raster.used()), corrected + super::wet::PAGE_BYTES);
    let frame = FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), single) };
    tight.test.discard_frame = true;
    submit_ready(&mut tight, frame).unwrap();
    assert!(!tight.test.discard_frame, "first attempt at tight grant was discarded");
    submit_ready(&mut tight, frame).unwrap();

    let second = ink([136., 128.], 16., [0.9, 0.1, 0.1, 1.]);
    let stroke2 = stroke_of(&layer, wash(), 2, &second);
    let remaining = tight.raster_tiers.raster.limit().saturating_sub(tight.raster_tiers.raster.used());
    let _zero_room = tight.raster_tiers.paint.charge(remaining);
    assert_eq!(tight.raster_tiers.raster.limit().saturating_sub(tight.raster_tiers.raster.used()), 0);
    let frame2 = FramePacket { dabs: &[second], dab_batches: std::slice::from_ref(&stroke2), ..packet(layer.scene(), single) };
    tight.test.discard_frame = true;
    submit_ready(&mut tight, frame2).unwrap();
    assert!(!tight.test.discard_frame, "second inject at zero free room was discarded");
    submit_ready(&mut tight, frame2).unwrap();

    let wet = tight.wet.target(target).unwrap();
    assert_eq!(wet.layer.resident.bytes() + wet.layer.growing.list.bytes() + wet.layer.inject_list.bytes(), dispatch_lists);
    assert_eq!(wet.layer.bytes(), super::WetLayer::atlas_bytes(1));
    assert_eq!(wet.charge.bytes(), wet.bytes());
    assert!(wet.charge.bytes() >= super::WetLayer::atlas_bytes(1));
    assert_eq!(wet.layer.growth_bytes(1), 0);
    assert_eq!(wet.layer.growth_bytes(33), 2 * super::WetLayer::ROW_BYTES);
    let chunk_jump = super::WetLayer::atlas_bytes(super::DISPATCH_SLOTS + 1) - super::WetLayer::atlas_bytes(super::DISPATCH_SLOTS);
    assert_eq!(chunk_jump, 128 * super::WetLayer::ROW_BYTES + dispatch_lists);
}

#[test]
fn stationary_painted_neighbour_matches_forced_bake_after_border_strip_update() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "stationary neighbour freshness");
    let target = target(&layer);
    let style = drying();
    draw(&mut r, &mut layer, style.clone(), 1, blue([264., 264.], 24.), false);
    until(&mut r, &layer, "initial cross-seam wash settles", |r| settled(r, target));
    let before_east = live_pixels(&r, target, [1, 0]);
    let before_diag = live_pixels(&r, target, [1, 1]);

    draw(&mut r, &mut layer, wash(), 2, ink([244., 244.], 8., [0.9, 0.1, 0.1, 1.]), false);
    let after_inject_east = live_pixels(&r, target, [1, 0]);
    let after_inject_diag = live_pixels(&r, target, [1, 1]);
    let bake_forced = |r: &WgpuRasterizer, tile: [u32; 2]| {
        let mut probe = r.wet.target(target).unwrap().layer.clone();
        let out = crate::test_support::page_texture(r, wgpu::TextureFormat::Rgba32Float);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut uploads = crate::Uploads::new(&r.device, 4096);
        let base = r.wet.target(target).unwrap().bases.get(&tile).and_then(Option::as_ref);
        probe.bake(&mut encoder, &mut uploads, tile, base, &out.create_view(&Default::default()), super::Finish::default()).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::complete_device(&r.device);
        float_pixels(r, &out)
    };
    let forced_east = bake_forced(&r, [1, 0]);
    let forced_diag = bake_forced(&r, [1, 1]);
    assert!(after_inject_east != before_east || after_inject_diag != before_diag, "inner border strip dab changes neighbouring silhouette");
    assert_eq!(after_inject_east, forced_east, "east neighbour matches forced bake immediately after inner border injection");
    assert_eq!(after_inject_diag, forced_diag, "diagonal neighbour matches forced bake immediately after inner border injection");

    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(16));
        idle(&mut r, &layer);
    }
    let settled_east = live_pixels(&r, target, [1, 0]);
    let settled_diag = live_pixels(&r, target, [1, 1]);
    assert_eq!(settled_east, bake_forced(&r, [1, 0]), "east neighbour matches forced bake after flow steps");
    assert_eq!(settled_diag, bake_forced(&r, [1, 1]), "diagonal neighbour matches forced bake after flow steps");
}

#[test]
fn discarded_step_frame_reuploads_parameters_on_retry() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "step param rollback");
    let target = target(&layer);
    draw(&mut r, &mut layer, wash(), 1, blue([128., 128.], 40.), false);
    until(&mut r, &layer, "first step uploads parameters", |r| r.wet.target(target).is_some_and(|w| w.layer.steps() > 0));
    assert!(r.wet.target(target).unwrap().layer.stepping.is_some());
    r.wet.target_mut(target).unwrap().look = super::Look { drying: 0., rewet_lift: 0., pin: 0.7 };
    std::thread::sleep(Duration::from_millis(20));
    r.test.discard_frame = true;
    idle(&mut r, &layer);
    assert!(!r.test.discard_frame, "the frame encoder was discarded");
    assert_eq!(r.wet.target(target).unwrap().layer.stepping, None, "Step::undo clears the cached parameter key so retry re-uploads");
    let before = r.wet.target(target).unwrap().layer.steps();
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    let wet = r.wet.target(target).unwrap();
    assert!(wet.layer.steps() > before, "retried frame stepped");
    assert_eq!(wet.layer.stepping, Some(super::Look { drying: 0., rewet_lift: 0., pin: 0.7 }), "retried frame uploaded the new parameters");
}

#[test]
fn consecutive_same_style_watercolor_batches_coalesce_into_one_inject_and_match_split() {
    let mut coalesced = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut split = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "coalesced inject");
    let target = target(&layer);
    let style = wash();
    let dabs: Vec<_> = (0..5).map(|i| blue([120. + i as f32 * 18., 128.], 24.)).collect();
    let batches: Vec<_> = (0..5).map(|i| DabBatch {
        stroke_id: StrokeId(1), style: style.clone(), first_dab: i as u32, dab_count: 1, first_stroke_dab: i as u64, stroke_end: false, damage: dabs[i].bounds(),
        ..batch(target)
    }).chain([DabBatch {
        stroke_id: StrokeId(1), style: style.clone(), first_dab: 5, dab_count: 0, first_stroke_dab: 5, stroke_end: true, damage: layer_core::Rect::EMPTY,
        ..batch(target)
    }]).collect();
    let frame = FramePacket { dabs: &dabs, dab_batches: &batches, commit_rasters: false, ..packet(layer.scene(), EXTENT) };
    let plan = coalesced.plan_wet(frame, false);
    assert_eq!(plan.ops.len(), 1, "five same-style batches plus trailing empty Up coalesce into one Op::Inject");
    assert!(matches!(plan.ops[0], (5, super::Op::Inject(ref items)) if items.len() == 6));
    submit_ready(&mut coalesced, frame).unwrap();
    assert_eq!(coalesced.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: 5, closed: true }));

    for (i, b) in batches.iter().enumerate() {
        let single = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(b), commit_rasters: false, ..packet(layer.scene(), EXTENT) };
        submit_ready(&mut split, single).unwrap();
        if i == 5 {
            assert_eq!(split.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: 5, closed: true }));
        }
    }
    let a = live_pixels(&coalesced, target, [0, 0]);
    let b = live_pixels(&split, target, [0, 0]);
    let worst = a.iter().zip(&b).flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs())).fold(0f32, f32::max);
    assert!(worst < 1e-5, "coalesced inject matches split batches: worst pixel diff {worst}");

    let mixed_dabs = [blue([128., 128.], 20.), blue([160., 128.], 20.)];
    let dry_batch = DabBatch {
        stroke_id: StrokeId(2), style: dry(), first_dab: 0, dab_count: 1, first_stroke_dab: 0, stroke_end: true, damage: mixed_dabs[0].bounds(),
        ..batch(target)
    };
    let wc_after = DabBatch {
        stroke_id: StrokeId(3), style: style.clone(), first_dab: 1, dab_count: 1, first_stroke_dab: 0, stroke_end: true, damage: mixed_dabs[1].bounds(),
        ..batch(target)
    };
    let mixed = FramePacket { dabs: &mixed_dabs, dab_batches: &[dry_batch, wc_after], ..packet(layer.scene(), EXTENT) };
    let mixed_plan = coalesced.plan_wet(mixed, false);
    assert!(mixed_plan.ops.iter().any(|(_, op)| matches!(op, super::Op::Backstop(t) if *t == target)), "intervening dry batch is never coalesced across");
}

#[test]
fn strained_frames_cap_at_one_tick_per_frame_and_slow_paper_time() {
    let mut wet = super::Wet::default();
    wet.set_display_rate(60);
    wet.timeline_mut().start(0);
    wet.stepped(1_000_000);
    wet.timed(2_000_000, Gpu::Elapsed(4_000_000));
    let mut now_ns = 34_000_000u64;
    let due_fast = wet.due_for(now_ns);
    assert_eq!(due_fast, 2, "a real gap with headroom keeps two-tick catch-up");
    for _ in 0..due_fast { wet.timeline_mut().advance(); }
    assert_eq!(wet.timeline_mut().paper(), 12);

    wet.timed(2_000_000, Gpu::Elapsed(14_000_000));
    for frame in 0..5 {
        now_ns += 40_000_000;
        let due = wet.due_for(now_ns);
        assert!(due <= 1, "frame {frame} behind budget must run at most one tick, got {due}");
        for _ in 0..due { wet.timeline_mut().advance(); }
    }
    assert_eq!(wet.timeline_mut().paper(), 12 + 5 * 6, "five slow frames advance paper time by five ticks");

    wet.timed(2_000_000, Gpu::Elapsed(4_000_000));
    for _ in 0..8 { wet.stepped(5_500_000); }
    for frame in 0..4 {
        now_ns += 40_000_000;
        let due = wet.due_for(now_ns);
        assert!(due <= 1, "high step cost frame {frame} must run at most one tick, got {due}");
        for _ in 0..due { wet.timeline_mut().advance(); }
    }
    assert_eq!(wet.timeline_mut().paper(), 12 + 9 * 6, "high step cost slows paper time without queuing debt");

    for _ in 0..32 { wet.stepped(1_000_000); }
    wet.timed(2_000_000, Gpu::Elapsed(4_000_000));
    now_ns += 34_000_000;
    let recovered = wet.due_for(now_ns);
    assert_eq!(recovered, 2, "once headroom and step cost recover, two-tick catch-up resumes");
}

#[test]
fn slow_cpu_frame_with_missing_gpu_sample_revokes_catchup_headroom() {
    let mut wet = super::Wet::default();
    wet.timeline_mut().start(0);
    let mut now_ns = 34_000_000u64;
    let unproven = wet.due_for(now_ns);
    assert_eq!(unproven, 1, "headroom starts unproven and caps at one tick");
    wet.timeline_mut().advance();
    assert_eq!(wet.timeline_mut().paper(), 6);

    wet.stepped(1_000_000);
    wet.timed(2_000_000, Gpu::Elapsed(4_000_000));
    now_ns += 34_000_000;
    assert_eq!(wet.due_for(now_ns), 2, "proven headroom enables two-tick catch-up");
    for _ in 0..2 { wet.timeline_mut().advance(); }
    assert_eq!(wet.timeline_mut().paper(), 18);

    wet.set_display_rate(60);
    now_ns += 34_000_000;
    assert_eq!(wet.due_for(now_ns), 1, "a display mode change clears headroom until proven");
    wet.timeline_mut().advance();
    assert_eq!(wet.timeline_mut().paper(), 24);

    wet.timed(2_000_000, Gpu::Elapsed(4_000_000));
    wet.timed(20_000_000, Gpu::Missing);
    now_ns += 34_000_000;
    let due = wet.due_for(now_ns);
    assert_eq!(due, 1, "a 20 ms CPU frame with a missing GPU sample must revoke catch-up headroom");
    wet.timeline_mut().advance();
    assert_eq!(wet.timeline_mut().paper(), 30, "one tick advances six paper units");
    assert_eq!(wet.due_for(now_ns), 0, "excess wall-time debt is retired");
}
