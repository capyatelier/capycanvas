use super::wet::{Gpu, Timing, Watermark, EPSILON, STALEST};
use crate::layer_tests::{batch, dab, placement::{paint, paint_document, paint_mut, set_source, target}};
use crate::test_support::{float_pixels, packet, submit_ready};
use crate::WgpuRasterizer;
use layer_core::{raster::{RasterPlane, RasterRevision}, BrushExecution, DefaultBrushPreset, Document, Point, Selection, SourceTarget, StrokeId, StrokeTool};
use layer_render::{CanvasRenderer, DabBatch, DabStyle, FramePacket};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const EXTENT: [u32; 2] = [512, 512];
const WIDE: [u32; 2] = [2048, 2048];
const DEADLINE: Duration = Duration::from_secs(30);
const STEP_PERIOD: Duration = Duration::from_nanos(16_666_667);
const MAX_STALLED_TURNS: usize = 256;
const STORED: f32 = 0.006;

fn wash() -> DabStyle {
    DabStyle::for_brush(&layer_core::default_brush(DefaultBrushPreset::WatercolorWash), StrokeTool::Brush)
}

fn drying() -> DabStyle {
    let mut style = wash();
    style.transport.as_mut().unwrap().water_load = 0.25;
    style
}

fn dry() -> DabStyle { crate::tests::test_style(BrushExecution::Dry) }

fn ink(center: [f32; 2], radius: f32, color: [f32; 4]) -> layer_render::Dab {
    let mut ink = dab(color);
    ink.center = Point { x: center[0], y: center[1] };
    ink.radii = [radius; 2];
    ink.contact[0] = 1.0;
    ink.previous_contact[0] = 1. / 240.;
    ink
}

fn blue(center: [f32; 2], radius: f32) -> layer_render::Dab { ink(center, radius, [0.2, 0.3, 0.8, 1.]) }

fn stroke_of(layer: &Document, mut style: DabStyle, id: u64, dab: &layer_render::Dab) -> DabBatch {
    let diameter = (dab.radii[0] * dab.radii[1]).sqrt() * 2.0;
    if diameter > 0.0 {
        style.diameter = diameter;
    }
    DabBatch { stroke_id: StrokeId(id), style, damage: dab.bounds(), ..batch(target(layer)) }
}

fn settle_pending(r: &mut WgpuRasterizer, view: layer_render::ViewState) {
    let deadline = Instant::now() + DEADLINE;
    while r.wash_work.is_none() && r.settling.is_some() {
        assert!(Instant::now() < deadline, "pending frame must settle: {:?}", r.outstanding_terms());
        r.poll_pending(view).unwrap();
        crate::test_support::complete(r);
    }
}

fn submit_pending(r: &mut WgpuRasterizer, frame: FramePacket<'_>) {
    submit_ready(r, frame).unwrap();
    settle_pending(r, frame.view);
}

fn draw_in(r: &mut WgpuRasterizer, layer: &mut Document, extent: [u32; 2], style: DabStyle, id: u64, dab: layer_render::Dab, pen_up: bool) {
    let stroke = stroke_of(layer, style, id, &dab);
    if pen_up { paint_mut(layer).raster = RasterRevision::pending(); }
    submit_pending(r, FramePacket { dabs: &[dab], dab_batches: &[stroke], ..packet(layer.scene(), extent) });
}

fn draw(r: &mut WgpuRasterizer, layer: &mut Document, style: DabStyle, id: u64, dab: layer_render::Dab, pen_up: bool) {
    draw_in(r, layer, EXTENT, style, id, dab, pen_up);
}

fn held_mark(r: &mut WgpuRasterizer, layer: &Document, extent: [u32; 2], dab: layer_render::Dab, mut stroke: DabBatch, commit_rasters: bool) {
    let mut dabs = [dab; 13];
    dabs[0].previous_contact[0] = 0.;
    for contact in &mut dabs[1..] { contact.previous_contact[1] = dab.contact[0]; }
    stroke.dab_count = dabs.len() as u32;
    submit_pending(r, FramePacket { dabs: &dabs, dab_batches: &[stroke], commit_rasters, ..packet(layer.scene(), extent) });
}

fn idle_in(r: &mut WgpuRasterizer, layer: &Document, extent: [u32; 2]) {
    submit_pending(r, FramePacket { composite_all: false, ..packet(layer.scene(), extent) });
}

fn idle(r: &mut WgpuRasterizer, layer: &Document) { idle_in(r, layer, EXTENT); }

fn idle_at(r: &mut WgpuRasterizer, layer: &Document, extent: [u32; 2], now: Instant) {
    let frame = FramePacket { composite_all: false, ..packet(layer.scene(), extent) };
    let preview = r.transform_preview.clone();
    let mut held = 0usize;
    loop {
        r.poll_pending(frame.view).unwrap();
        crate::test_support::pace(r);
        if r.can_submit() {
            match r.submission_turn(frame, preview.as_ref()) {
                layer_render::SubmissionTurn::Ready(ready) => {
                    r.submit_ready_at(ready, frame, now).unwrap();
                    return;
                }
                layer_render::SubmissionTurn::Held => {}
                layer_render::SubmissionTurn::Refused(_, error) => panic!("idle frame refused: {error}"),
            }
        }
        if crate::compile::tests::queued_recipes(&r.compilation) != 0 {
            std::thread::sleep(Duration::from_millis(1));
        } else {
            assert!(held < MAX_STALLED_TURNS, "idle frame stayed held after {held} turns");
            crate::test_support::complete(r);
            std::thread::yield_now();
            held += 1;
        }
    }
}

fn until_in(r: &mut WgpuRasterizer, layer: &Document, extent: [u32; 2], what: &str, mut done: impl FnMut(&mut WgpuRasterizer) -> bool) {
    let view = packet(layer.scene(), extent).view;
    let mut now = r.wet.step_origin(Instant::now());
    let start_paper = r.wet.timeline_mut().paper();
    let max_paper = super::wet::FORCED_PAPER * 2;
    let mut progress = (start_paper, r.wet.writes(), r.wet.writing(), r.wet.targets().len());
    let mut stepped = false;
    let mut stalled = 0usize;
    while !done(r) {
        if crate::compile::tests::queued_recipes(&r.compilation) != 0 {
            r.poll_pending(view).unwrap();
            std::thread::sleep(Duration::from_millis(1));
            continue;
        }
        assert!(stalled < MAX_STALLED_TURNS, "{what} stalled after {stalled} frames");
        assert!(r.wet.timeline_mut().paper().saturating_sub(start_paper) <= max_paper, "{what} after {max_paper} paper units");
        now += STEP_PERIOD;
        idle_at(r, layer, extent, now);
        crate::test_support::complete(r);
        r.poll_pending(view).unwrap();
        stepped = true;
        let next = (r.wet.timeline_mut().paper(), r.wet.writes(), r.wet.writing(), r.wet.targets().len());
        if next != progress {
            progress = next;
            stalled = 0;
        } else {
            stalled += 1;
            if stalled > 8 { std::thread::sleep(Duration::from_millis(1)); }
        }
    }
    if stepped { r.wet.reanchor(Instant::now()); }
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
    let mut fresh = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "flowing wash");
    let contact = blue([200., 200.], 60.);
    held_mark(&mut r, &layer, EXTENT, contact, stroke_of(&layer, wash(), 1, &contact), true);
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(WIDE, "paced wash");
    let (target, dabs) = wide_wash(&mut r, &layer);
    let (tiles, budget) = (r.wet.target(target).unwrap().layer.tiles().count(), r.wet.budget());
    assert!(tiles > budget + 8, "the trail spans more tiles than one frame writes: {tiles}");
    let wet = r.wet.target(target).unwrap();
    assert!(layer_render::watercolor_footprint(&dabs, false, wet.tiles()).all(|tile| wet.current(tile)), "every inked tile is written in its frame");
    for dab in &dabs {
        let centre = [dab.center.x as u32, dab.center.y as u32];
        let page = live_pixels(&r, target, centre.map(|v| v / crate::PAGE_SIZE));
        let [cx, cy] = centre.map(|v| (v % crate::PAGE_SIZE) as f32);
        let visible = page.iter().enumerate().any(|(i, pixel)| {
            let x = (i as u32 % crate::PAGE_SIZE) as f32 - cx;
            let y = (i as u32 / crate::PAGE_SIZE) as f32 - cy;
            x*x + y*y <= dab.radii[0].powi(2) && pixel[3] >= 1. / 255.
        });
        assert!(visible, "the dab at {centre:?} must show ink inside its footprint in its first frame");
    }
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(WIDE, "timed wash");
    wide_wash(&mut r, &layer);
    until_in(&mut r, &layer, WIDE, "a flowing wash times its frames", |r| r.wet.budget() != 12);
}

#[test]
fn a_frame_is_timed_from_its_ready_turn_through_its_submission_and_not_while_parked() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    wet.timed(period.as_nanos() as u64, Gpu::Completed { elapsed_ns: 1_000_000, paced: true });
    assert_eq!(wet.budget(), 7, "render-thread time over its share still halves the budget");
}

#[test]
fn only_work_completed_within_its_share_lets_the_solver_recover() {
    let mut wet = super::Wet::default();
    wet.set_display_rate(120);
    let mut frames = |cpu_ms: u64, on_time: bool| -> Vec<u8> {
        let gpu = Gpu::Completed { elapsed_ns: if on_time { 1_000_000 } else { 9_000_000 }, paced: on_time };
        (0..8).map(|_| { wet.timed(cpu_ms * 1_000_000, gpu); wet.strain() }).collect()
    };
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
    let mut attached = crate::AttachedRenderer(Some(Box::new(pinned_renderer(Default::default()).unwrap())));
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "steady flow");
    let contact = blue([256., 256.], 60.);
    held_mark(&mut r, &layer, EXTENT, contact, stroke_of(&layer, wash(), 1, &contact), true);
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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

fn settled_wash(r: &mut WgpuRasterizer, name: &str) -> (Document, SourceTarget) {
    let mut layer = paint_document(EXTENT, name);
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let (layer, target) = settled_wash(&mut r, "sub-epsilon change");
    let tile = [0, 0];
    step_with(&mut r, &layer, target, true, only(tile, EPSILON, 0));
    assert!(written(&r, target, tile), "a change of epsilon is written in its frame");
    let frames: Vec<bool> = (0..STALEST).map(|_| { step_with(&mut r, &layer, target, true, only(tile, EPSILON / 64., 0)); written(&r, target, tile) }).collect();
    assert!(!frames[0] && frames.contains(&true), "a change below epsilon waits and is written within the cap: {frames:?}");
}

#[test]
fn a_narrow_contact_writes_changes_that_can_show_in_a_single_pixel() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "sub-cell change");
    draw(&mut r, &mut layer, drying(), 1, blue([200., 200.], 3.), false);
    let target = target(&layer);
    until(&mut r, &layer, "the wash settles", |r| settled(r, target));
    step_with(&mut r, &layer, target, true, only([0, 0], EPSILON / 8., 0));
    assert!(written(&r, target, [0, 0]), "concentrating pigment in a touched pixel can make the change visible");
}

#[test]
fn a_faint_due_tile_is_written_eight_frames_after_it_falls_due_while_strong_tiles_fill_every_budget() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let (layer, target) = settled_wash(&mut r, "border change");
    step_with(&mut r, &layer, target, true, |_| (EPSILON, 0));
    step_with(&mut r, &layer, target, true, only([0, 0], EPSILON, 1));
    assert!(written(&r, target, [0, 0]) && written(&r, target, [1, 0]), "the east border flag writes the east neighbour");
    assert!(!written(&r, target, [0, 1]) && !written(&r, target, [1, 1]), "unflagged neighbours wait");
}

#[test]
fn steps_not_yet_sampled_count_toward_a_tiles_change() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let (layer, target) = settled_wash(&mut r, "unsampled steps");
    let tile = [0, 0];
    step_with(&mut r, &layer, target, true, only(tile, EPSILON, 0));
    step_with(&mut r, &layer, target, true, only(tile, EPSILON / 2., 0));
    assert!(!written(&r, target, tile), "half of epsilon waits");
    step_with(&mut r, &layer, target, false, only(tile, 0., 0));
    assert!(written(&r, target, tile), "an unsampled step counts at the tile's last sampled rate");
}

#[test]
fn a_capture_after_skipped_writes_saves_the_exact_projection() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let (mut layer, target) = settled_wash(&mut r, "capture after skips");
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
fn a_capture_writes_every_tile_before_it_reads_the_layer_and_later_steps_leave_its_root() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let bits = |pixels: &[[f32; 4]]| pixels.iter().map(|pixel| pixel.map(f32::to_bits)).collect::<Vec<_>>();
    let differing = |a: &[[u32; 4]], b: &[[u32; 4]]| a.len().abs_diff(b.len()) + a.iter().zip(b).filter(|(a, b)| a != b).count();
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "lifted wash");
    let before = layer.clone();
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let reading = r.prioritize_raster_presentation();
    draw(&mut r, &mut layer, wash(), 1, blue([300., 260.], 60.), true);
    let captured = paint(&layer).raster.try_data().unwrap().unwrap();
    assert!(captured.tiles.values().all(|tile| tile.try_backing().is_none() && tile.content_version().resolved().is_none()),
        "the capture's comparisons are still reading back");
    let shown = display_pixels(&r);
    drop(reading);
    let mut reopened = pinned_renderer(Default::default()).unwrap();
    let saved = crate::layer_tests::erase::saved(&layer).unwrap();
    crate::test_support::submit_settled(&mut reopened, packet(saved.scene(), EXTENT));
    let reopened_pixels = display_pixels(&reopened);
    let max_diff = difference(&reopened_pixels, &shown);
    assert!(reopened_pixels.len() == shown.len() && max_diff <= 1. / 255.,
        "the capture frame stays within one stored color step of Save: max diff {max_diff}");
    crate::test_support::submit_settled(&mut r, FramePacket { composite_all: false, ..packet(layer.scene(), EXTENT) });
    let at_rest = bits(&display_pixels(&r));
    assert_eq!(differing(&bits(&reopened_pixels), &at_rest), 0, "the settled picture matches what Save reopens");
    let target = target(&layer);
    for revision in [&before, &layer] {
        crate::test_support::submit_settled(&mut r, FramePacket { restore_rasters: &[(target, paint(revision).raster.clone())], ..packet(revision.scene(), EXTENT) });
    }
    assert_eq!(differing(&bits(&display_pixels(&r)), &at_rest), 0, "Redo restores the same picture as at rest");
}

#[test]
fn a_nonfinal_slice_injects_but_leaves_steps_and_the_capture_to_the_final_slice() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "sliced capture");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(40));
    paint_mut(&mut layer).raster = RasterRevision::pending();
    let root = paint(&layer).raster.clone();
    let projection = r.wet.target(target).unwrap().state.projection;
    submit_ready(&mut r, FramePacket { commit_rasters: false, composite_all: false, ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(!r.wet.flushed(target, &root), "a nonfinal slice flushes nothing");
    assert_eq!(r.wet.target(target).unwrap().state.projection, projection, "a nonfinal slice runs no step");
    idle(&mut r, &layer);
    assert!(r.wet.flushed(target, &root) && stale(&r, target) == 0, "the final slice flushes the wash");
}

#[test]
fn a_settlement_continuation_does_no_wet_work() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let (projection, written) = (r.wet.target(target).unwrap().state.projection, r.wet.writes());
    r.wet_plan = plan;
    r.submit_frame(frame, None, true, Instant::now()).unwrap();
    let wet = r.wet.target(target).unwrap();
    assert!(wet.state.projection == projection && r.wet.watermark(target).is_some_and(|mark| mark.accepted == 1) && r.wet.writes() == written && !r.wet.flushed(target, &root),
        "a continuation leaves the wash and the layer as the producing frame fixed them");
}

#[test]
fn a_display_reset_keeps_the_wash_and_rewrites_it_in_the_reset_frame() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "restored wash");
    let target = target(&layer);
    let first = blue([200., 200.], 60.);
    let start = stroke_of(&layer, wash(), 1, &first);
    submit_ready(&mut r, FramePacket { dabs: &[first], dab_batches: std::slice::from_ref(&start), ..packet(layer.scene(), EXTENT) }).unwrap();
    let session = r.wet.target(target).unwrap().session;
    let mut once = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    assert_eq!(Watermark::admit(Some(mark), &at(4, 7, 0, true)).unwrap(), (0, ended), "a close whose earlier dabs were refused ends the wash at its last accepted dab");
    assert_eq!(Watermark::admit(Some(ended), &at(4, 2, 1, true)).unwrap(), (1, ended), "a repeated end is a no-op");
    assert!(Watermark::admit(Some(ended), &at(4, 3, 1, false)).is_err(), "an ended stroke cannot be extended");
    assert_eq!(Watermark::admit(Some(ended), &at(3, 0, 5, false)).unwrap(), (5, ended), "an older stroke injects nothing");
    assert_eq!(Watermark::admit(Some(ended), &at(5, 0, 2, false)).unwrap().1.accepted, 2, "a new stroke starts its own watermark");
    assert!(Watermark::admit(Some(ended), &at(5, 1, 2, false)).is_err(), "a new stroke cannot start past its first dab");
}

#[test]
fn a_new_generation_takes_a_replay_from_zero_and_an_ended_wash_takes_no_extension() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    assert!(r.wet.target(target).is_some_and(|wet| wet.ended && wet.state.stroke == StrokeId(2)) && r.wet_status().unowned.is_empty(), "the ended wash is kept");
}

#[test]
fn discarded_frames_leave_the_wash_its_writes_and_its_capture_as_they_were() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "discarded frames");
    let contact = blue([200., 200.], 60.);
    let stroke = stroke_of(&layer, wash(), 1, &contact);
    r.test.discard_frame = true;
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(!r.test.discard_frame, "the painted frame was dropped");
    let target = target(&layer);
    assert!(r.wet.targets().is_empty() && r.wet.watermark(target).is_none(), "a dropped frame starts no wash");
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), EXTENT) }).unwrap();
    let mut once = pinned_renderer(Default::default()).unwrap();
    submit_ready(&mut once, FramePacket { dabs: &[contact], dab_batches: &[stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert!(wet_pixels(&r, target) == wet_pixels(&once, target), "the resubmitted stroke matches a single injection");

    let before = r.wet.target(target).unwrap().clone();
    std::thread::sleep(Duration::from_millis(40));
    r.test.discard_frame = true;
    idle(&mut r, &layer);
    assert!(!r.test.discard_frame, "the stepping frame was dropped");
    let after = r.wet.target(target).unwrap();
    assert!(after.state.projection == before.state.projection && after.state.written == before.state.written, "a dropped step leaves the projection and its writes as they were");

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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "settling wash");
    draw(&mut r, &mut layer, drying(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    assert_eq!(r.wet_status().wet.iter().map(|wash| (wash.target, wash.stroke)).collect::<Vec<_>>(), vec![(target, StrokeId(1))], "the wash reports its newest stroke");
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
    submit_pending(&mut r, FramePacket { dabs: &[thaw], dab_batches: &[stroke], ..packet(layer.scene(), EXTENT) });
    backed(&layer);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(r.wet.target(target).is_some_and(|wet| !wet.frozen), "a wash thawed before its capture keeps flowing");
}

#[test]
fn a_wash_freezes_twenty_paper_seconds_after_its_last_dab() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "forced freeze");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(!frozen(&r, target), "a fresh wash flows");
    let inked = r.wet.target(target).unwrap().state.inked;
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "dry then wash");
    let (wet, red) = (blue([200., 200.], 60.), ink([230., 200.], 12., [1., 0., 0., 1.]));
    submit_pending(&mut r, FramePacket { dabs: &[red], dab_batches: &[stroke_of(&layer, dry(), 1, &red)], ..packet(layer.scene(), EXTENT) });
    submit_ready(&mut r, FramePacket { dabs: &[wet], dab_batches: &[stroke_of(&layer, wash(), 2, &wet)], ..packet(layer.scene(), EXTENT) }).unwrap();
    let pixel = at(&live_pixels(&r, target(&layer), [0, 0]), [230, 200]);
    assert!(pixel[3] > 0.99 && pixel[0] > 0.05, "the wash takes the Dry stroke as its base: {pixel:?}");
}

#[test]
fn a_prediction_on_a_wet_layer_leaves_the_wash_flowing() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    assert!(r.wet.watermark(target) == watermark && r.preview_layers.is_empty(), "a Watercolor prediction neither injects nor draws");
    assert!(r.display_published() && r.accepted_previews(target).is_empty(), "a Watercolor prediction neither stages preview outputs nor blocks display composition");
}

#[test]
fn a_transform_after_its_handoff_moves_the_wash_as_stored_paint_and_cancel_restores_it() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "transformed wash");
    draw(&mut r, &mut layer, wash(), 1, blue([128., 128.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(40));
    idle(&mut r, &layer);
    hand_off(&mut r, &mut layer);
    let still = FramePacket { composite_all: false, ..packet(layer.scene(), EXTENT) };
    crate::test_support::submit_settled(&mut r, still);
    let before = crate::scene::scale::tests::display_pixels(&r);
    let preview = layer_render::TransformPreview::single(1, false, target, None,
        layer_core::ImageTransform { placement: layer_core::LayerPlacement::from_affine(layer_core::Affine::translation(Point { x: 256., y: 0. })), ..Default::default() });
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(EXTENT, "prepared over a wash");
    draw(&mut r, &mut layer, wash(), 1, blue([128., 128.], 60.), false);
    let target = target(&layer);
    r.wet.target_mut(target).unwrap().ended = true;
    let preview = layer_render::TransformPreview::single(1, false, target, None,
        layer_core::ImageTransform { placement: layer_core::LayerPlacement::from_affine(layer_core::Affine::translation(Point { x: 256., y: 0. })), ..Default::default() });
    r.set_transform_preview(Some(&preview)).unwrap();
    idle(&mut r, &layer);
    let wet = r.wet.target_mut(target).unwrap();
    (wet.ended, wet.state.projection) = (false, wet.state.projection + 1);
    assert!(stale(&r, target) > 0, "the wash has stepped past its last write");
    let transform = layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage: layer_core::CoverageSnapshot::reveal_all(layer.artwork.coverage.next_handle(), EXTENT, [0; 2]),
        kind: layer_core::RasterOperationKind::Transform(preview.targets[0].transform.clone()) };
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
fn the_bake_keeps_alpha_lock() {
    for (name, base) in [("transparent", None), ("partly opaque", Some(128))] {
        let mut r = pinned_renderer(Default::default()).unwrap();
        let mut layer = paint_document(EXTENT, name);
        if let Some(alpha) = base { set_source(&mut layer, layer_core::color::source::rgba8_source(EXTENT, |_, _| [200, 200, 200, alpha])); }
        idle(&mut r, &layer);
        let mut style = wash();
        style.alpha_locked = true;
        let contact = ink([200., 200.], 60., [0.01, 0.01, 0.6, 1.]);
        held_mark(&mut r, &layer, EXTENT, contact, stroke_of(&layer, style, 1, &contact), true);
        let pixels: Vec<_> = wet_pixels(&r, target(&layer)).into_values().flatten().collect();
        let base = base.map_or(0., |alpha| f32::from(alpha) / 255.);
        assert!(pixels.iter().all(|pixel| (pixel[3] - base).abs() < 0.003), "{name}: alpha lock keeps the layer's alpha");
        if base > 0. { assert!(pixels.iter().any(|pixel| (pixel[2] - pixel[0]).abs() > 0.01), "{name}: the wash recolours the layer"); }
    }
}

#[test]
fn a_selection_keeps_the_wash_inside_it() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "selection off the cell grid");
    let mut style = wash();
    style.selection = Some(std::sync::Arc::new(Selection::polygon(vec![Point { x: 199., y: 0. }, Point { x: 202., y: 0. }, Point { x: 202., y: 512. }, Point { x: 199., y: 512. }]).unwrap()));
    let mut water = ink([200., 200.], 60., [1., 1., 1., 1.]);
    water.radii = [60., 60.];
    let water_dabs = [water; 4];
    let mut water_style = style.clone();
    water_style.diameter = 120.;
    let water_stroke = DabBatch { stroke_id: StrokeId(1), style: water_style, dab_count: 4, damage: water.bounds(), ..batch(target(&layer)) };
    submit_ready(&mut r, FramePacket { dabs: &water_dabs, dab_batches: &[water_stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    let dye = ink([200., 150.], 8., [0.05, 0.05, 0.6, 1.]);
    let dye_dabs = [dye; 4];
    let mut dye_style = style;
    dye_style.diameter = 16.;
    let dye_stroke = DabBatch { stroke_id: StrokeId(2), style: dye_style, dab_count: 4, damage: dye.bounds(), ..batch(target(&layer)) };
    submit_ready(&mut r, FramePacket { dabs: &dye_dabs, dab_batches: &[dye_stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    let target = target(&layer);
    assert_eq!(at(&live_pixels(&r, target, [0, 0]), [200, 180])[3], 0., "the strip starts with clear water");
    until(&mut r, &layer, "pigment flows along a strip of cells whose centres are unselected", |r| at(&live_pixels(r, target, [0, 0]), [200, 180])[3] > 0.);
    let pixels = live_pixels(&r, target, [0, 0]);
    assert!(pixels.iter().enumerate().all(|(index, pixel)| (199..202).contains(&(index % 256)) || pixel[3] == 0.), "nothing leaves the selection");
}

#[test]
fn a_first_watercolor_stroke_settles_saved_wetness_and_cancel_restores_it() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let request = layer_render::RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None, enclosure: None,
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
    layer.artwork.paint.insert(layer_core::authored::PortableId::random(), layer_core::authored::PaintSource {
        domain: [layer_core::MAX_EXTENT; 2], raster: RasterRevision::backed(RasterData { tiles, watercolor: None }), base: None, operations: Default::default() }).unwrap()
}

#[test]
fn washes_over_a_photo_change_only_the_pixels_they_reach() {
    use layer_core::raster::{RasterData, RasterTile, TileBlob, TileKey, TILE_SIZE};
    const PHOTO: [u32; 2] = [2048, 1024];
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut layer = paint_document(PHOTO, "washes over a photo");
    let descriptor = layer.composition().color.paint_descriptor();
    let samples: Vec<u8> = (0..TILE_SIZE * TILE_SIZE).flat_map(|i| [(i % TILE_SIZE) as u8, (i / TILE_SIZE) as u8, 200, 255]).collect();
    assert_eq!(descriptor.byte_len([TILE_SIZE; 2]), Some(samples.len()));
    let photo = RasterTile::backed(TileBlob::encode(descriptor, &samples).unwrap());
    let tiles: Vec<[u32; 2]> = (0..32).map(|i| [i % 8, i / 8]).collect();
    paint_mut(&mut layer).raster = RasterRevision::backed(RasterData {
        tiles: tiles.iter().map(|&coordinate| (TileKey { plane: RasterPlane::Color, coordinate }, photo.clone())).collect(), watercolor: None });
    submit_ready(&mut r, packet(layer.scene(), PHOTO)).unwrap();
    let target = target(&layer);
    let before = stored_pixels(&mut r, target, [0, 0]);
    for id in 0..8u64 {
        let y = 128. + 256. * (id % 4) as f32;
        let points: Vec<_> = (0..64).map(|step| [96. + 29. * step as f32, y]).collect();
        let (dabs, stroke) = trail(&layer, id + 1, &points, 32.);
        submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &[stroke], ..packet(layer.scene(), PHOTO) }).unwrap();
        for _ in 0..4 { idle_in(&mut r, &layer, PHOTO); }
        hand_off(&mut r, &mut layer);
        idle_in(&mut r, &layer, PHOTO);
    }
    for tile in tiles {
        let after = stored_pixels(&mut r, target, tile);
        let changed = |rows: std::ops::Range<usize>| rows.flat_map(|y| y * 256..(y + 1) * 256)
            .filter(|&i| after[i].iter().zip(before[i]).any(|(after, before)| (after - before).abs() > 0.01)).count();
        assert!(changed(96..160) > 0, "the washes paint tile {tile:?}");
        assert_eq!(changed(0..32) + changed(224..256), 0, "the washes change pixels they do not reach in tile {tile:?}");
    }
}

#[test]
fn growth_past_the_document_tile_limit_closes_its_link_and_keeps_the_wash() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut artwork = layer_core::authored::Artwork::new(EXTENT).unwrap();
    let [(_, first), (_, second)] = ["first", "second"].map(|name| crate::test_support::add_paint(&mut artwork, name, EXTENT));
    let layer = Document::from_artwork(artwork).unwrap();
    for (id, target, center) in [(1, first, [100., 100.]), (2, second, [400., 400.])] {
        let contact = blue(center, 30.);
        let stroke = DabBatch { target, ..stroke_of(&layer, wash(), id, &contact) };
        submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[stroke], ..packet(layer.scene(), EXTENT) }).unwrap();
    }
    let held: BTreeMap<_, std::collections::BTreeSet<_>> = [first, second].map(|target| (target, r.wet.target(target).unwrap().layer.tiles().collect())).into();
    let page = |tile| r.native_key_bytes(TileKey { plane: RasterPlane::Color, coordinate: tile });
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let (mut layer, wet, other) = beside_the_wash(&mut r, "growth beside a stroke");
    let held: BTreeMap<_, std::collections::BTreeSet<_>> = [(wet, r.wet.target(wet).unwrap().layer.tiles().collect())].into();
    let SourceTarget::Paint(handle) = other else { unreachable!() };
    layer.artwork.paint.get_mut(handle).unwrap().raster = RasterRevision::pending();
    let red = ink([400., 400.], 30., [1., 0., 0., 1.]);
    let stroke = DabBatch { target: other, ..stroke_of(&layer, dry(), 2, &red) };
    let page = r.native_key_bytes(TileKey { plane: RasterPlane::Color, coordinate: [0, 0] });
    let room = r.growth_room(FramePacket { dabs: &[red], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), EXTENT) }, &held);
    assert_eq!(MAX_PUBLICATION_BYTES - room.bytes, page * (held[&wet].len() as u64 + 1), "the ceiling holds the new tile of a stroke captured in the same frame");
}

fn beside_the_wash(r: &mut WgpuRasterizer, name: &str) -> (Document, SourceTarget, SourceTarget) {
    let mut layer = paint_document(EXTENT, name);
    let contact = blue([200., 200.], 60.);
    held_mark(r, &layer, EXTENT, contact, stroke_of(&layer, wash(), 1, &contact), true);
    let wet = target(&layer);
    let other = crate::layer_tests::placement::append_paint(&mut layer, "Dry", layer_core::authored::PaintSource { domain: EXTENT,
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
    layer_render::FillPreview { transaction: 1, revision: 0, target, operations: vec![operation] }
}

#[test]
fn a_region_request_leases_only_the_layers_its_sources_read() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let (layer, wet, other) = beside_the_wash(&mut r, "region beside a wash");
    let request = layer_render::RegionRequest { trail: None, fill_areas: None, colour_mode: Default::default(), fill: None, reference_count: None, paper: None, enclosure: None,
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let mut r = pinned_renderer(Default::default()).unwrap();
    let (mut layer, wet, other) = beside_the_wash(&mut r, "fill beside a wash");
    let lines = crate::layer_tests::placement::append_paint(&mut layer, "Lines", layer_core::authored::PaintSource { domain: EXTENT,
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let frame = std::sync::Arc::new(crate::artwork::Frame::new(packet(requested.scene(), EXTENT)));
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
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let frame = std::sync::Arc::new(crate::artwork::Frame::new(packet(requested.scene(), EXTENT)));
    drop(crate::artwork::PendingFrame::new(frame, packet(requested.scene(), EXTENT).view, StrokeId(1), None));
    assert!(owned.iter().all(RasterRevision::failed), "a dropped frame fails every pending root its snapshots request");
    let orphaned = [RasterRevision::pending(), RasterRevision::pending()];
    let requested = requesting(&orphaned);
    let _ = r.raster_dependencies_ready(packet(requested.scene(), EXTENT), None);
    assert!(orphaned.iter().all(RasterRevision::failed), "a pending root the live layer no longer holds fails instead of waiting forever");
}

#[test]
fn a_fill_preview_whose_edges_take_fresh_ink_reads_them_again() {
    let mut r = pinned_renderer(Default::default()).unwrap();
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
    let dispatch_lists = 3 * super::DISPATCH_BYTES as u64 + super::CONTACT_BYTES;
    let fine = super::CellPitch::Fine;
    let corrected = super::WetLayer::atlas_bytes(single, &[[0, 0]], fine) + super::wet::PAGE_BYTES;
    let old = corrected - dispatch_lists;

    let try_reserve = |room: u64| {
        let mut r = crate::memory::memory_tests::renderer(
            layer.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() },
        ).unwrap();
        let display_room = r.scene_tiers.display.limit().saturating_sub(r.scene_tiers.display.used());
        let _display = r.scene_tiers.display.charge(display_room.saturating_sub(room));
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

    assert!(!try_reserve(old), "one-tile admission must charge the tile and contact dispatch buffers");
    assert!(try_reserve(corrected), "one-tile admission must fit at the exact charge");

    let mut tight = pinned_renderer(Default::default()).unwrap();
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
    assert_eq!(wet.layer.resident.bytes() + wet.layer.growing.list.bytes() + wet.layer.inject_list.bytes()
        + wet.layer.contact_groups.iter().map(wgpu::Buffer::size).sum::<u64>(), dispatch_lists);
    assert_eq!(wet.layer.bytes(), super::WetLayer::atlas_bytes(single, &[[0, 0]], fine));
    assert_eq!(wet.charge.bytes(), wet.layer.bytes());
    assert!(wet.charge.bytes() >= super::WetLayer::atlas_bytes(single, &[[0, 0]], fine));
    assert_eq!(wet.layer.growth_bytes(&[[1, 0]]), 0);
    let carry_bytes = |rows: u32| {
        let (_, w, h) = super::carry_f16_layout(rows * super::ATLAS_SLOTS, fine);
        u64::from(w) * u64::from(h) * 24
    };
    let row_bytes = super::WetLayer::row_bytes(fine);
    let extra: Vec<[u32; 2]> = (1..=32u32).map(|x| [x, 0]).collect();
    let growth = wet.layer.growth_bytes(&extra);
    assert_eq!(growth, 2 * row_bytes + carry_bytes(2) + super::DAB_PACKET_FIXED_BYTES + super::coarse::STATE_FLAGS_BYTES);
    let many_lo = vec![[0, 0]; super::DISPATCH_SLOTS];
    let many_hi = vec![[0, 0]; super::DISPATCH_SLOTS + 1];
    let chunk_jump = super::WetLayer::atlas_bytes(single, &many_hi, fine) - super::WetLayer::atlas_bytes(single, &many_lo, fine);
    assert_eq!(chunk_jump, 128 * row_bytes + (carry_bytes(256) - carry_bytes(128))
        + (2 + super::DISPATCH_SLOTS / super::CONTACT_TILES) as u64 * super::DISPATCH_BYTES as u64
        + (super::DISPATCH_SLOTS / super::CONTACT_TILES) as u64 * super::CONTACT_BYTES);
    let before_packet = wet.layer.dab_packet_buf.size();
    let base_growth_without_packet = 2 * (row_bytes - super::ATLAS_SLOTS as u64 * super::DAB_PACKET_TILE_BYTES)
        + carry_bytes(2) + super::coarse::STATE_FLAGS_BYTES;
    let mut grow_enc = crate::submission::CommandEncoder::new(&tight.device, &Default::default());
    assert_eq!(tight.wet.target_mut(target).unwrap().layer.allocate_batch(&mut grow_enc, &extra), Some(true));
    let replacement_packet = tight.wet.target(target).unwrap().layer.dab_packet_buf.size();
    assert_eq!(replacement_packet, super::DAB_PACKET_FIXED_BYTES + 64 * super::DAB_PACKET_TILE_BYTES);
    assert!(replacement_packet > before_packet);
    assert_eq!(growth - base_growth_without_packet, replacement_packet);
}

#[test]
fn stationary_painted_neighbour_matches_forced_bake_after_border_strip_update() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "stationary neighbour freshness");
    let target = target(&layer);
    let style = drying();
    let seed_dabs = [blue([264., 264.], 24.); 4];
    let seed_batch = DabBatch { dab_count: 4, ..stroke_of(&layer, style.clone(), 1, &seed_dabs[0]) };
    submit_ready(&mut r, FramePacket { dabs: &seed_dabs, dab_batches: &[seed_batch], ..packet(layer.scene(), EXTENT) }).unwrap();
    until(&mut r, &layer, "initial cross-seam wash settles", |r| settled(r, target));
    let before_east = live_pixels(&r, target, [1, 0]);
    let before_diag = live_pixels(&r, target, [1, 1]);

    let rim_dabs = [ink([244., 244.], 12., [0.9, 0.1, 0.1, 1.]); 4];
    let rim_batch = DabBatch { dab_count: 4, stroke_end: false, ..stroke_of(&layer, wash(), 2, &rim_dabs[0]) };
    submit_ready(&mut r, FramePacket { dabs: &rim_dabs, dab_batches: &[rim_batch], ..packet(layer.scene(), EXTENT) }).unwrap();
    let after_inject_east = live_pixels(&r, target, [1, 0]);
    let after_inject_diag = live_pixels(&r, target, [1, 1]);
    let bake_forced = |r: &WgpuRasterizer, tile: [u32; 2]| {
        let mut probe = r.wet.target(target).unwrap().layer.clone();
        let out = crate::test_support::page_texture(r, wgpu::TextureFormat::Rgba32Float);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut uploads = crate::Uploads::new(&r.device, 4096);
        let base = r.wet.target(target).unwrap().state.bases.get(&tile).and_then(Option::as_ref).map(|base| &base.view);
        probe.bake(&mut encoder, &mut uploads, tile, base, &out.create_view(&Default::default()), false).unwrap();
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
fn discarded_inject_and_step_frame_rolls_back_and_matches_clean_retry() {
    let extent = [256, 256];
    let run = |discard_second: bool| {
        let mut r = pinned_renderer(Default::default()).unwrap();
        let ready = Instant::now();
        let layer = paint_document(extent, "rollback retry");
        let target = target(&layer);
        let style = wash();
        let d0 = blue([96., 128.], 24.);
        let b0 = DabBatch {
            stroke_id: StrokeId(1),
            first_dab: 0,
            dab_count: 1,
            first_stroke_dab: 0,
            stroke_end: false,
            style: style.clone(),
            damage: d0.bounds(),
            ..batch(target)
        };
        submit_ready(&mut r, FramePacket { dabs: &[d0], dab_batches: &[b0], ..packet(layer.scene(), extent) }).unwrap();
        let d1 = blue([128., 128.], 24.);
        let b1 = DabBatch {
            stroke_id: StrokeId(1),
            stroke_start: false,
            first_dab: 0,
            dab_count: 1,
            first_stroke_dab: 1,
            stroke_end: true,
            style,
            damage: d1.bounds(),
            ..batch(target)
        };
        let frame1 = FramePacket { dabs: &[d1], dab_batches: &[b1], ..packet(layer.scene(), extent) };
        std::thread::sleep(Duration::from_nanos(16_666_667).saturating_sub(ready.elapsed()));
        r.wet.timeline_mut().stop();
        r.wet.timeline_mut().start(0);
        let paper = r.wet.timeline_mut().paper();
        if discard_second {
            r.test.discard_frame = true;
            submit_ready(&mut r, frame1).unwrap();
            assert!(!r.test.discard_frame, "second frame was discarded");
            assert_eq!(r.wet.timeline_mut().paper(), paper);
            assert_eq!(r.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: 1, closed: false }));
            assert_eq!(r.wet.target(target).unwrap().strokes.len(), 1);
            assert_eq!(r.wet.target(target).unwrap().brush_slots_used, 1);
        }
        submit_ready(&mut r, frame1).unwrap();
        assert_eq!(r.wet.timeline_mut().paper(), paper + 6, "both runs accept one paper tick");
        assert_eq!(r.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: 2, closed: true }));
        assert!(r.wet.target(target).unwrap().strokes.is_empty());
        assert_eq!(r.wet.target(target).unwrap().brush_slots_used, 0);
        live_pixels(&r, target, [0, 0])
    };
    let clean = run(false);
    let retried = run(true);
    assert_eq!(clean, retried, "retry after discarded inject + stroke end must match clean run bit-for-bit");
}

fn brush_record(r: &WgpuRasterizer, target: SourceTarget, slot: u32) -> [f32; super::BRUSH_RECORD_STRIDE as usize / 4] {
    let bytes = crate::test_support::buffer_bytes(r, r.wet.target(target).unwrap().layer.brush_record_buffer());
    let start = slot as usize * super::BRUSH_RECORD_STRIDE as usize;
    std::array::from_fn(|word| {
        let at = start + 4 * word;
        f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
    })
}

#[test]
fn swept_film_opens_with_the_remaining_brush_load_even_without_a_paper_tick() {
    let extent = [256, 256];
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(extent, "brush opening");
    let target = target(&layer);
    let style = wash();
    let d = blue([80., 128.], 12.);
    let base = DabBatch { stroke_id: StrokeId(1), style, damage: d.bounds(), stroke_end: false, ..batch(target) };
    submit_ready(&mut r, FramePacket { dabs: &[d], dab_batches: std::slice::from_ref(&base), ..packet(layer.scene(), extent) }).unwrap();
    drain_gpu(&mut r, layer.scene(), extent);
    let now = web_time::Instant::now() + Duration::from_secs(5);
    r.wet.timeline_mut().stop();
    let slot = r.wet.target(target).unwrap().strokes[&StrokeId(1)].slots[0];
    let mut prior = brush_record(&r, target, slot);
    for i in 1..=2 {
        let mut d = blue([80. + 35. * i as f32, 128.], 12.);
        d.motion = [35., 0.];
        let b = DabBatch { stroke_start: false, first_stroke_dab: i, damage: d.bounds(), ..base.clone() };
        let paper = r.wet.timeline_mut().paper();
        submit_wet_at(&mut r, FramePacket { dabs: &[d], dab_batches: &[b], ..packet(layer.scene(), extent) }, now);
        assert_eq!(r.wet.timeline_mut().paper(), paper);
        let values = brush_record(&r, target, slot);
        if i == 2 {
            assert_eq!(&values[56..60], &prior[..4]);
            assert_eq!(&values[60..63], &prior[44..47]);
        }
        assert!(values[0] > 0. && values[0] < prior[0], "the moving brush spends remaining water");
        assert!(values[44] > 0. && values[44] < prior[44], "the moving brush spends remaining pigment");
        prior = values;
    }
}

#[test]
fn consecutive_same_style_watercolor_batches_coalesce_into_one_inject_and_match_split() {
    let mut coalesced = pinned_renderer(Default::default()).unwrap();
    let mut grouped = pinned_renderer(Default::default()).unwrap();
    let mut split = pinned_renderer(Default::default()).unwrap();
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

    let mut group_damage = dabs[0].bounds();
    for d in &dabs[1..] { group_damage = group_damage.union(d.bounds()); }
    let single_batch = [DabBatch {
        stroke_id: StrokeId(1), style: style.clone(), first_dab: 0, dab_count: 5, first_stroke_dab: 0, stroke_end: true, damage: group_damage,
        ..batch(target)
    }];
    submit_ready(&mut grouped, FramePacket { dabs: &dabs, dab_batches: &single_batch, commit_rasters: false, ..packet(layer.scene(), EXTENT) }).unwrap();
    let a = live_pixels(&coalesced, target, [0, 0]);
    let g = live_pixels(&grouped, target, [0, 0]);
    assert_eq!(a, g, "coalesced same-stroke batches must match a single grouped batch bit-for-bit");

    for (i, b) in batches.iter().enumerate() {
        let single = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(b), commit_rasters: false, ..packet(layer.scene(), EXTENT) };
        submit_ready(&mut split, single).unwrap();
        if i == 5 {
            assert_eq!(split.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: 5, closed: true }));
        }
    }
    let b = live_pixels(&split, target, [0, 0]);
    let worst = a.iter().zip(&b).flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs())).fold(0f32, f32::max);
    assert!(worst < 0.03, "coalesced inject matches split-frame batches within frame-group tolerance: worst pixel diff {worst}");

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

#[test]
fn due_contact_tick_runs_coarse_before_inject_while_zero_tick_keeps_same_frame_contact() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let extent = [256, 256];
    let layer = paint_document(extent, "a1 frame order");
    let target = target(&layer);
    let style = wash();

    let first = blue([48., 48.], 20.);
    let batch1 = stroke_of(&layer, style.clone(), 1, &first);
    submit_ready(&mut r, FramePacket { dabs: &[first], dab_batches: &[batch1], ..packet(layer.scene(), extent) }).unwrap();
    let zero_tick_px = live_pixels(&r, target, [0, 0]);
    assert!(at(&zero_tick_px, [48, 48])[3] > 0.05, "zero-tick first contact preserves same-frame visibility");

    std::thread::sleep(Duration::from_millis(22));
    let mut second = ink([180., 180.], 28., [0.9, 0.1, 0.1, 1.]);
    second.flow = 1.0;
    second.motion = [16., 0.];
    second.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let seconds = [second; 4];
    let batch2 = DabBatch { dab_count: 4, ..stroke_of(&layer, style, 2, &second) };
    submit_ready(&mut r, FramePacket { dabs: &seconds, dab_batches: &[batch2], ..packet(layer.scene(), extent) }).unwrap();

    let wet = r.wet.target(target).unwrap();
    let cslot = wet.layer.coarse.tile_slot([0, 0]).unwrap();
    let meta = float_pixels(&r, wet.layer.coarse.meta_texture());
    let w = wet.layer.coarse.meta_texture().width() as usize;
    let ox = (cslot % super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
    let oy = (cslot / super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
    let cell_9_9 = meta[(oy + 9) * w + (ox + 9)];
    assert_eq!(cell_9_9[0], 0.0, "restriction on due contact tick must read opening dry mobility 0, got {cell_9_9:?}");
    let after_px = live_pixels(&r, target, [0, 0]);
    assert!(at(&after_px, [180, 180])[3] > 0.05, "new dab still injects and renders after opening coarse step");

    std::thread::sleep(Duration::from_millis(22));
    let mut third = ink([184., 180.], 28., [0.9, 0.1, 0.1, 1.]);
    third.flow = 1.0;
    third.motion = [16., 0.];
    third.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let batch3 = stroke_of(&layer, wash(), 3, &third);
    submit_ready(&mut r, FramePacket { dabs: &[third], dab_batches: &[batch3], ..packet(layer.scene(), extent) }).unwrap();
    let wet = r.wet.target(target).unwrap();
    let meta_next = float_pixels(&r, wet.layer.coarse.meta_texture());
    let cell_9_9_next = meta_next[(oy + 9) * w + (ox + 9)];
    assert!(cell_9_9_next[0] > 0.2, "next due tick sees the previously injected wash in restriction: {cell_9_9_next:?}");
}

#[test]
fn sliding_forces_are_invariant_to_packet_partitioning_and_coalesced_up_closes_the_stroke() {
    let extent = [512, 512];
    let layer = paint_document(extent, "sliding drag");
    let target = target(&layer);
    let style = wash();

    let mut dabs = Vec::new();
    let motions = [[4.0f32, 0.0], [5.0, 0.0], [6.0, 0.0], [7.0, 0.0]];
    let mut x = 180.0f32;
    for m in motions {
        x += m[0];
        let mut d = blue([x, 256.], 36.);
        d.motion = m;
        d.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
        dabs.push(d);
    }

    let mut seed = blue([200., 256.], 80.);
    seed.flow = 1.0;
    let run_partition = |chunk_size: usize| {
        let mut r = pinned_renderer(Default::default()).unwrap();
        let seed_batch = stroke_of(&layer, style.clone(), 1, &seed);
        held_mark(&mut r, &layer, extent, seed, seed_batch, false);
        let mut sent = 0u64;
        for chunk in dabs.chunks(chunk_size) {
            let batch = DabBatch {
                stroke_id: StrokeId(2),
                first_dab: 0,
                dab_count: chunk.len() as u32,
                first_stroke_dab: sent,
                stroke_end: false,
                style: style.clone(),
                damage: chunk[0].bounds(),
                ..batch(target)
            };
            sent += chunk.len() as u64;
            submit_ready(&mut r, FramePacket {
                dabs: chunk,
                dab_batches: &[batch],
                commit_rasters: false,
                ..packet(layer.scene(), extent)
            }).unwrap();
        }
        assert_eq!(r.wet.target(target).unwrap().layer.steps(), 0);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut uploads = crate::Uploads::new(&r.device, 4096);
        let wet = r.wet.target_mut(target).unwrap();
        wet.layer.step(&mut encoder, &mut uploads, super::Tick { grow: true }).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::complete_device(&r.device);
        let wet = r.wet.target(target).unwrap();
        let u = float_pixels(&r, wet.layer.coarse.u_texture());
        let w = wet.layer.coarse.u_texture().width() as usize;
        let cslot = wet.layer.coarse.tile_slot([0, 0]).unwrap();
        let ox = (cslot % super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
        let oy = (cslot / super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
        let mut patch = Vec::new();
        for ly in 0..16 {
            for lx in 0..16 {
                patch.push(u[(oy + ly) * w + (ox + lx)]);
            }
        }
        patch
    };

    let whole = run_partition(4);
    let split = run_partition(1);
    let peak_u = whole.iter().map(|v| v[0].hypot(v[1])).fold(0f32, f32::max);
    assert!(peak_u > 0.2, "Moving dabs must drive coarse velocity: peak={peak_u}");
    for (a, b) in whole.iter().zip(&split) {
        assert_eq!([a[0].to_bits(), a[1].to_bits()], [b[0].to_bits(), b[1].to_bits()],
            "packet grouping changed coarse velocity: {a:?}, {b:?}");
    }

    let mut r = pinned_renderer(Default::default()).unwrap();
    let append = DabBatch {
        stroke_id: StrokeId(7),
        first_dab: 0,
        dab_count: 2,
        first_stroke_dab: 0,
        stroke_end: false,
        style: style.clone(),
        damage: dabs[0].bounds(),
        ..batch(target)
    };
    let empty_up = DabBatch {
        stroke_id: StrokeId(7),
        first_dab: 2,
        dab_count: 0,
        first_stroke_dab: 2,
        stroke_end: true,
        style,
        damage: dabs[1].bounds(),
        ..batch(target)
    };
    submit_ready(&mut r, FramePacket { dabs: &dabs[..2], dab_batches: &[append, empty_up], ..packet(layer.scene(), extent) }).unwrap();
    assert!(!r.wet.target(target).unwrap().strokes.contains_key(&StrokeId(7)), "coalesced empty Up must close the stroke");
}

#[test]
fn cold_wet_admission_charges_large_document_coarse_grids_and_multi_row_peak() {
    let huge = [131_072u32, 131_072];
    assert_eq!(super::coarse::grid_bytes(huge), 1_720_976);
    let layer = paint_document(huge, "huge cold wet admission");
    let contact = blue([128., 128.], 20.);
    let stroke = stroke_of(&layer, wash(), 1, &contact);
    let fine = super::CellPitch::Fine;
    let needed = super::WetLayer::atlas_bytes(huge, &[[0, 0]], fine) + super::wet::PAGE_BYTES;
    let undercharged = needed - 1_000_000;

    let try_reserve = |room: u64| {
        let mut r = crate::memory::memory_tests::renderer(
            layer.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() },
        ).unwrap();
        let display_room = r.scene_tiers.display.limit().saturating_sub(r.scene_tiers.display.used());
        let _display = r.scene_tiers.display.charge(display_room.saturating_sub(room));
        r.publish_memory();
        r.factory.memory_budget().flush_reports();
        r.refresh_memory_limits();
        let available = r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
        let _hold = r.raster_tiers.paint.charge(available.saturating_sub(room));
        assert_eq!(r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used()), room);
        let frame = FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), huge) };
        r.wet_plan = r.plan_wet(frame, false);
        assert_eq!(r.wet_plan.bytes, needed);
        r.reserve_wet()
    };

    assert!(!try_reserve(undercharged), "tight grant short of full 131,072^2 coarse grids must be refused");
    assert!(try_reserve(needed), "exact grant covering full coarse grids and labels must be admitted");

    let mut cold = crate::memory::memory_tests::renderer(
        layer.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() },
    ).unwrap();
    let cold_room = needed + super::wet::PAGE_BYTES;
    let display_room = cold.scene_tiers.display.limit().saturating_sub(cold.scene_tiers.display.used());
    let _display = cold.scene_tiers.display.charge(display_room.saturating_sub(cold_room));
    cold.publish_memory();
    cold.factory.memory_budget().flush_reports();
    cold.refresh_memory_limits();
    let available = cold.raster_tiers.raster.limit().saturating_sub(cold.raster_tiers.raster.used());
    let _hold = cold.raster_tiers.paint.charge(available.saturating_sub(cold_room));
    assert_eq!(cold.raster_tiers.raster.limit().saturating_sub(cold.raster_tiers.raster.used()), cold_room);
    let cold_frame = FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stroke), ..packet(layer.scene(), huge) };
    let uploads_before = cold.uploads.memory_bytes()[0];
    {
        let mut measure_cold_alloc = |extent: [u32; 2]| -> Option<(u64, usize)> {
            let mut probe_enc = crate::submission::CommandEncoder::new(&cold.device, &Default::default());
            let mut probe_uploads = crate::Uploads::new(&cold.device, 4096);
            let paper = cold.wet.flat_paper(&cold.device, &cold.queue);
            pollster::block_on(cold.device.compilation().unwrap().prepare_all(super::pipelines(&cold).kernels())).unwrap();
            crate::test_support::complete_device(&cold.device);
            let before = cold.device.generate_allocator_report()?;
            let before_total = before.total_allocated_bytes;
            let before_large = before.allocations.iter().filter(|a| (600_000..=1_150_000).contains(&a.size)).count();
            let mut probe = super::WetLayer::new_for_tiles(&cold.device, super::pipelines(&cold).clone(), paper, crate::paper::Grain::FLAT, extent, &[[0, 0]]).unwrap();
            probe.allocate_batch(&mut probe_enc, &[[0, 0]]).unwrap();
            probe.prepare(&mut probe_enc, &mut probe_uploads).unwrap();
            let after = cold.device.generate_allocator_report()?;
            let delta = after.total_allocated_bytes.saturating_sub(before_total);
            let added_large = after.allocations.iter().filter(|a| (600_000..=1_150_000).contains(&a.size)).count().saturating_sub(before_large);
            probe_uploads.finish(&probe_enc);
            probe_enc.submit(&cold.queue);
            drop(probe);
            crate::test_support::complete_device(&cold.device);
            Some((delta, added_large))
        };
        if let (Some((small_delta, small_large)), Some((huge_delta, huge_large))) = (measure_cold_alloc([512, 512]), measure_cold_alloc(huge)) {
            let grid_extra = huge_delta.saturating_sub(small_delta);
            let expected_grids = super::coarse::grid_bytes(huge).saturating_sub(super::coarse::grid_bytes([512, 512]));
            assert!(
                grid_extra <= expected_grids + 256 * 1024,
                "131,072^2 cold grids must not allocate 1.72 MB hidden staging: grid_extra={grid_extra} expected={expected_grids} (huge_delta={huge_delta} small_delta={small_delta})"
            );
            assert_eq!(
                huge_large.saturating_sub(small_large),
                2,
                "131,072^2 cold grids must allocate only the two persistent grids (not two extra staging buffers): huge_large={huge_large} small_large={small_large}"
            );
        }
    }
    submit_ready(&mut cold, cold_frame).unwrap();
    let uploads_after = cold.uploads.memory_bytes()[0];
    assert!(
        uploads_after.saturating_sub(uploads_before) <= 128 * 1024,
        "131,072^2 topology upload must stay incremental, not allocate 1.72 MB staging: before={uploads_before} after={uploads_after}"
    );
    let cold_wet = cold.wet.target(target(&layer)).unwrap();
    assert_eq!(cold_wet.layer.bytes(), super::WetLayer::atlas_bytes(huge, &[[0, 0]], fine));
    assert_eq!(cold_wet.charge.bytes(), cold_wet.layer.bytes());

    let multi_extent = [8192u32, 8192];
    let spaced: Vec<[u32; 2]> = (0..5u32).flat_map(|y| (0..5u32).map(move |x| [x * 6, y * 6])).collect();
    let one_tile_bytes = super::WetLayer::atlas_bytes(multi_extent, &[[0, 0]], fine);
    let multi_bytes = super::WetLayer::atlas_bytes(multi_extent, &spaced, fine);
    assert!(
        multi_bytes >= one_tile_bytes + 2 * super::coarse::COARSE_ROW_BYTES,
        "cold multi-row coarse footprint must charge multi-row peak: multi={multi_bytes} one={one_tile_bytes}"
    );

    let multi_doc = paint_document(multi_extent, "warm 1-to-4 coarse growth");
    let multi_target = target(&multi_doc);
    let mut r = crate::memory::memory_tests::renderer(
        multi_doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() },
    ).unwrap();
    let seed = blue([128., 128.], 20.);
    let seed_batch = stroke_of(&multi_doc, wash(), 1, &seed);
    submit_ready(&mut r, FramePacket { dabs: &[seed], dab_batches: &[seed_batch], ..packet(multi_doc.scene(), multi_extent) }).unwrap();

    let dabs: Vec<_> = spaced.iter().skip(1).map(|&[tx, ty]| blue([tx as f32 * 256. + 128., ty as f32 * 256. + 128.], 20.)).collect();
    let grow_batch = DabBatch {
        stroke_id: StrokeId(2),
        first_dab: 0,
        dab_count: dabs.len() as u32,
        first_stroke_dab: 0,
        stroke_end: false,
        style: wash(),
        damage: dabs[0].bounds(),
        ..batch(multi_target)
    };
    let grow_frame = FramePacket { dabs: &dabs, dab_batches: std::slice::from_ref(&grow_batch), ..packet(multi_doc.scene(), multi_extent) };
    let planned = r.plan_wet(grow_frame, false);
    assert!(planned.bytes >= 4 * super::coarse::COARSE_ROW_BYTES, "1->4 warm jump must reserve all 4 new coarse rows: {}", planned.bytes);
    let room = planned.bytes + (dabs.len() as u64) * super::wet::PAGE_BYTES;
    let display_room = r.scene_tiers.display.limit().saturating_sub(r.scene_tiers.display.used());
    let _display = r.scene_tiers.display.charge(display_room.saturating_sub(room));
    r.publish_memory();
    r.factory.memory_budget().flush_reports();
    r.refresh_memory_limits();
    let available = r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
    let _hold = r.raster_tiers.paint.charge(available.saturating_sub(room));
    submit_ready(&mut r, grow_frame).unwrap();
    let grown = r.wet.target(multi_target).unwrap();
    assert_eq!(grown.layer.tiles().count(), spaced.len());
    assert_eq!(grown.charge.bytes(), grown.layer.bytes());
}

#[test]
fn aba_packet_collects_due_forces_for_target_before_first_exchange() {
    let extent = [512, 512];
    let make_doc = || {
        let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let (_, ta) = crate::test_support::add_paint(&mut artwork, "A", extent);
        let (_, tb) = crate::test_support::add_paint(&mut artwork, "B", extent);
        let doc = Document::from_artwork(artwork).unwrap();
        (doc, ta, tb)
    };
    let run_order = |interleave_b: bool| {
        let (doc, ta, tb) = make_doc();
        let mut r = pinned_renderer(Default::default()).unwrap();
        let style = wash();
        let mut seed = blue([256., 256.], 64.);
        seed.flow = 1.0;
        let seeds = [seed; 4];
        let seed_batch = DabBatch { dab_count: 4, ..stroke_of(&doc, style.clone(), 1, &seed) };
        submit_ready(&mut r, FramePacket { dabs: &seeds, dab_batches: &[seed_batch], ..packet(doc.scene(), extent) }).unwrap();
        std::thread::sleep(Duration::from_millis(22));

        let mut a1 = blue([256., 256.], 32.);
        a1.motion = [0., 0.];
        let mut b1 = ink([128., 128.], 24., [0.8, 0.2, 0.2, 1.]);
        b1.motion = [0., 0.];
        let mut a2 = blue([264., 256.], 32.);
        a2.motion = [16., 0.];
        a2.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];

        if interleave_b {
            let dabs = [a1, b1, a2];
            let batches = [
                DabBatch { stroke_id: StrokeId(2), first_dab: 0, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: style.clone(), damage: a1.bounds(), ..batch(ta) },
                DabBatch { stroke_id: StrokeId(3), first_dab: 1, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: style.clone(), damage: b1.bounds(), ..batch(tb) },
                DabBatch { stroke_id: StrokeId(2), first_dab: 2, dab_count: 1, first_stroke_dab: 1, stroke_end: false, style, damage: a2.bounds(), ..batch(ta) },
            ];
            submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }).unwrap();
        } else {
            let dabs = [a1, a2];
            let batches = [
                DabBatch { stroke_id: StrokeId(2), first_dab: 0, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: style.clone(), damage: a1.bounds(), ..batch(ta) },
                DabBatch { stroke_id: StrokeId(2), first_dab: 1, dab_count: 1, first_stroke_dab: 1, stroke_end: false, style, damage: a2.bounds(), ..batch(ta) },
            ];
            submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }).unwrap();
        }
        let wet = r.wet.target(ta).unwrap();
        assert_eq!(wet.layer.steps(), 1);
        let u = float_pixels(&r, wet.layer.coarse.u_texture());
        let w = wet.layer.coarse.u_texture().width() as usize;
        let cslot = wet.layer.coarse.tile_slot([0, 0]).unwrap();
        let ox = (cslot % super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
        let oy = (cslot / super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
        let mut patch = Vec::new();
        for ly in 0..16 {
            for lx in 0..16 {
                patch.push(u[(oy + ly) * w + (ox + lx)]);
            }
        }
        patch
    };

    let aa = run_order(false);
    let aba = run_order(true);
    let peak_aba = aba.iter().map(|v| v[0].hypot(v[1])).fold(0f32, f32::max);
    let max_diff = aa.iter().zip(&aba)
        .flat_map(|(x, y)| (0..2).map(move |k| (x[k] - y[k]).abs()))
        .fold(0f32, f32::max);
    assert!(peak_aba > 0.2, "A/B/A moving dab must drive coarse velocity on the same tick: peak={peak_aba}");
    assert!(max_diff < 1e-6, "A/B/A must match A/A coarse velocity at the same tick: max_diff={max_diff}");
}

#[test]
fn early_coarse_flow_cost_is_included_in_catch_up_budget_decision() {
    let mut wet = super::wet::Wet::default();
    wet.set_display_rate(60);
    wet.timed(2_000_000, Gpu::Elapsed(4_000_000));
    wet.timeline_mut().start(0);
    wet.stepped(2_000_000);
    assert_eq!(wet.due_for(34_000_000), 2, "2 ms lattice-only cost passes 4.17 ms 60 Hz catch-up cutoff");
    let mut wet_full = super::wet::Wet::default();
    wet_full.set_display_rate(60);
    wet_full.timed(2_000_000, Gpu::Elapsed(4_000_000));
    wet_full.timeline_mut().start(0);
    wet_full.stepped(4_000_000 + 2_000_000);
    assert_eq!(wet_full.due_for(34_000_000), 1, "combined 4 ms early coarse flow + 2 ms lattice cost must cap catch-up to 1 tick");

    let extent = [512, 512];
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let (_, ta) = crate::test_support::add_paint(&mut artwork, "A", extent);
    let (_, tb) = crate::test_support::add_paint(&mut artwork, "B", extent);
    let doc = Document::from_artwork(artwork).unwrap();
    let mut r = pinned_renderer(Default::default()).unwrap();
    if !r.device.features().contains(wgpu::Features::TIMESTAMP_QUERY) { return; }
    let style = wash();
    let mut seed_a = blue([256., 256.], 64.);
    seed_a.flow = 1.0;
    let mut seed_b = ink([256., 256.], 64., [0.8, 0.2, 0.2, 1.]);
    seed_b.flow = 1.0;
    let dabs = [seed_a, seed_b];
    let batches = [
        DabBatch { stroke_id: StrokeId(1), first_dab: 0, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: style.clone(), damage: seed_a.bounds(), ..batch(ta) },
        DabBatch { stroke_id: StrokeId(2), first_dab: 1, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: style.clone(), damage: seed_b.bounds(), ..batch(tb) },
    ];
    submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }).unwrap();
    std::thread::sleep(Duration::from_millis(22));

    let mut move_a = blue([264., 256.], 32.);
    move_a.motion = [16., 0.];
    move_a.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let mut move_b = ink([264., 256.], 32., [0.8, 0.2, 0.2, 1.]);
    move_b.motion = [16., 0.];
    move_b.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let two_dabs = [move_a, move_b];
    let two_batches = [
        DabBatch { stroke_id: StrokeId(1), first_dab: 0, dab_count: 1, first_stroke_dab: 1, stroke_end: false, style: style.clone(), damage: move_a.bounds(), ..batch(ta) },
        DabBatch { stroke_id: StrokeId(2), first_dab: 1, dab_count: 1, first_stroke_dab: 1, stroke_end: false, style: style.clone(), damage: move_b.bounds(), ..batch(tb) },
    ];
    submit_ready(&mut r, FramePacket { dabs: &two_dabs, dab_batches: &two_batches, ..packet(doc.scene(), extent) }).unwrap();
    idle_in(&mut r, &doc, extent);
    assert_eq!(r.wet.step_costs(), 0, "unmeasured second early coarse flow must not leak a lattice-only sample into cost history");

    std::thread::sleep(Duration::from_millis(22));
    let mut move_a2 = blue([272., 256.], 32.);
    move_a2.motion = [16., 0.];
    move_a2.previous_contact = [1.0 / 240.0, 1.0, 0.0, 0.0];
    let one_batch = [DabBatch { stroke_id: StrokeId(1), first_dab: 0, dab_count: 1, first_stroke_dab: 2, stroke_end: false, style, damage: move_a2.bounds(), ..batch(ta) }];
    submit_ready(&mut r, FramePacket { dabs: &[move_a2], dab_batches: &one_batch, ..packet(doc.scene(), extent) }).unwrap();
    until_in(&mut r, &doc, extent, "combined early coarse flow + lattice step cost sample resolves", |r| r.wet.step_costs() >= 1);
}

#[test]
fn warm_aba_zero_tick_admission_resizes_coarse_atlas_once_in_order() {
    let extent = [8192u32, 8192];
    let spaced: Vec<[u32; 2]> = (0..5u32).flat_map(|y| (0..5u32).map(move |x| [x * 6, y * 6])).take(12).collect();
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let (_, ta) = crate::test_support::add_paint(&mut artwork, "A", extent);
    let (_, tb) = crate::test_support::add_paint(&mut artwork, "B", extent);
    let doc = Document::from_artwork(artwork).unwrap();

    let make_packet_data = || {
        let mut dabs = Vec::with_capacity(12);
        for &[tx, ty] in &spaced[1..8] {
            dabs.push(blue([tx as f32 * 256. + 128., ty as f32 * 256. + 128.], 20.));
        }
        let b_dab = ink([128., 128.], 20., [0.8, 0.2, 0.2, 1.]);
        dabs.push(b_dab);
        for &[tx, ty] in &spaced[8..12] {
            dabs.push(blue([tx as f32 * 256. + 128., ty as f32 * 256. + 128.], 20.));
        }
        let batches = vec![
            DabBatch { stroke_id: StrokeId(2), first_dab: 0, dab_count: 7, first_stroke_dab: 0, stroke_end: false, style: wash(), damage: dabs[0].bounds(), ..batch(ta) },
            DabBatch { stroke_id: StrokeId(3), first_dab: 7, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: dry(), damage: b_dab.bounds(), ..batch(tb) },
            DabBatch { stroke_id: StrokeId(2), first_dab: 8, dab_count: 4, first_stroke_dab: 7, stroke_end: false, style: wash(), damage: dabs[8].bounds(), ..batch(ta) },
        ];
        (dabs, batches)
    };

    let seed_renderer = || {
        let mut r = crate::memory::memory_tests::renderer(
            doc.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() },
        ).unwrap();
        let seed = blue([128., 128.], 20.);
        let seed_batch = DabBatch { stroke_id: StrokeId(1), style: wash(), damage: seed.bounds(), ..batch(ta) };
        submit_ready(&mut r, FramePacket { dabs: &[seed], dab_batches: &[seed_batch], ..packet(doc.scene(), extent) }).unwrap();
        r.wet.timeline_mut().stop();
        assert_eq!(r.wet.target(ta).unwrap().layer.coarse_atlas_rows(), 1);
        r
    };

    let mut r = seed_renderer();
    let (dabs, batches) = make_packet_data();
    let frame = FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) };
    let planned = r.plan_wet(frame, false);
    assert!(planned.bytes >= 4 * super::coarse::COARSE_ROW_BYTES, "planned bytes must cover 1->4 jump: {}", planned.bytes);
    let room = planned.bytes + 13 * super::wet::PAGE_BYTES;
    let display_room = r.scene_tiers.display.limit().saturating_sub(r.scene_tiers.display.used());
    let _display = r.scene_tiers.display.charge(display_room.saturating_sub(room));
    r.publish_memory();
    r.factory.memory_budget().flush_reports();
    r.refresh_memory_limits();
    let available = r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
    let _hold = r.raster_tiers.paint.charge(available.saturating_sub(room));
    let now = web_time::Instant::now();
    assert!(r.wet.timeline_mut().seal().is_none(), "frame must exercise zero-tick A/B/A path");
    r.wet_plan = r.plan_wet(frame, false);
    assert!(r.reserve_wet(), "tight grant must admit zero-tick A/B/A frame");
    r.begin_wet(frame, false);
    let mut enc = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let before_gpu = r.device.generate_allocator_report().map(|rep| rep.total_allocated_bytes);
    r.run_wet(0, frame, now, &mut enc).unwrap();
    let after_a1 = r.wet.target(ta).unwrap();
    assert_eq!(after_a1.layer.coarse_atlas_rows(), 4, "first A group must resize coarse atlas directly 1->4 once");
    assert_eq!(after_a1.layer.tiles().count(), 8, "first A group must activate only tiles 1..=8 in order");
    for &t in &spaced[8..12] {
        assert!(after_a1.layer.slot(t).is_none(), "tile {t:?} from second A group must not activate before B");
    }
    r.run_wet(1, frame, now, &mut enc).unwrap();
    assert_eq!(r.wet.target(ta).unwrap().layer.tiles().count(), 8);
    r.run_wet(2, frame, now, &mut enc).unwrap();
    let after_a2 = r.wet.target(ta).unwrap();
    assert_eq!(after_a2.layer.coarse_atlas_rows(), 4, "second A group must not trigger a second coarse resize");
    assert_eq!(after_a2.layer.tiles().count(), 12, "second A group must activate remaining tiles 9..=12");
    if let Some(before) = before_gpu {
        let delta = r.device.generate_allocator_report().unwrap().total_allocated_bytes.saturating_sub(before);
        let one_resize_upper = planned.bytes + 512 * 1024;
        assert!(
            delta <= one_resize_upper,
            "zero-tick A/B/A encoder must not retain an intermediate 2-row generation: delta={delta} limit={one_resize_upper}"
        );
    }
    r.wet.abandon();
    drop(enc);

    let mut r_full = seed_renderer();
    let full_steps_before = r_full.wet.target(ta).unwrap().layer.steps();
    let full_frame = FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) };
    let full_plan = r_full.plan_wet(full_frame, false);
    let full_room = full_plan.bytes + 13 * super::wet::PAGE_BYTES + r_full.stamp_source_reserve_bytes(tb, Some(doc.scene()));
    let display_room = r_full.scene_tiers.display.limit().saturating_sub(r_full.scene_tiers.display.used());
    let _display2 = r_full.scene_tiers.display.charge(display_room.saturating_sub(full_room));
    r_full.publish_memory();
    r_full.factory.memory_budget().flush_reports();
    r_full.refresh_memory_limits();
    let available = r_full.raster_tiers.raster.limit().saturating_sub(r_full.raster_tiers.raster.used());
    let _hold2 = r_full.raster_tiers.paint.charge(available.saturating_sub(full_room));
    submit_ready(&mut r_full, full_frame).unwrap();
    let grown = r_full.wet.target(ta).unwrap();
    assert_eq!(grown.layer.steps(), full_steps_before, "full submission must remain a zero-tick frame");
    assert_eq!(grown.layer.coarse_atlas_rows(), 4);
    assert_eq!(grown.layer.tiles().count(), 12);
    assert_eq!(grown.charge.bytes(), grown.layer.bytes());
}

fn drain_gpu(r: &mut WgpuRasterizer, scene: layer_core::SceneView<'_>, extent: [u32; 2]) {
    for _ in 0..3 {
        let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
        let _ = r.poll_pending(packet(scene, extent).view);
    }
}

#[test]
fn budgeted_scheduler_holds_frame_budget_and_floors_at_twenty_ticks_per_second() {
    let period = 1_000_000_000u64 / 60;
    let non_tick = 4_666_666u64;
    let mut cheap = super::Wet::default();
    cheap.set_display_rate(60);
    cheap.timeline_mut().start(0);
    for _ in 0..8 {
        cheap.stepped(2_000_000);
        cheap.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick + 2_000_000), 1);
    }
    assert_eq!(cheap.tick_interval(), 1);
    let mut now_ns = 0u64;
    let mut cheap_ticks = 0u64;
    for _ in 0..60 {
        now_ns += period;
        let due = cheap.due_for(now_ns + 4_000_000);
        cheap_ticks += due;
        for _ in 0..due { cheap.timeline_mut().advance(); }
    }
    assert_eq!(cheap_ticks, 60, "cheap ticks must hold full 60 Hz paper");
    assert_eq!(cheap.timeline_mut().paper(), 360);

    let mut slow2 = super::Wet::default();
    slow2.set_display_rate(60);
    slow2.timeline_mut().start(0);
    for _ in 0..8 {
        slow2.stepped(24_000_000);
        slow2.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick + 24_000_000), 1);
    }
    assert_eq!(slow2.tick_interval(), 2);
    let mut now2 = 0u64;
    let mut ticks2 = 0u64;
    let mut skipped2 = 0u64;
    let mut total_gpu2 = 0u64;
    for _ in 0..60 {
        now2 += period;
        let due = slow2.due_for(now2 + 4_000_000);
        assert!(due <= 1);
        if due == 0 { skipped2 += 1; }
        ticks2 += due;
        total_gpu2 += non_tick + due * 24_000_000;
        for _ in 0..due { slow2.timeline_mut().advance(); }
    }
    assert_eq!((ticks2, skipped2), (30, 30), "24 ms tick over 12 ms budget must run on every 2nd frame");
    assert_eq!(slow2.timeline_mut().paper(), 180);
    assert!(total_gpu2 / 60 <= period + 1, "mean frame GPU must stay within 60 Hz display period");

    let mut slow3 = super::Wet::default();
    slow3.set_display_rate(60);
    slow3.timeline_mut().start(0);
    for _ in 0..8 {
        slow3.stepped(36_000_000);
        slow3.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick + 36_000_000), 1);
    }
    assert_eq!(slow3.tick_interval(), 3);
    let mut now3 = 0u64;
    let mut ticks3 = 0u64;
    for _ in 0..60 {
        now3 += period;
        let due = slow3.due_for(now3 + 4_000_000);
        ticks3 += due;
        for _ in 0..due { slow3.timeline_mut().advance(); }
    }
    assert_eq!(ticks3, 20, "36 ms tick over 12 ms budget must run on every 3rd frame");
    assert_eq!(slow3.timeline_mut().paper(), 120);

    let mut extreme = super::Wet::default();
    extreme.set_display_rate(60);
    extreme.timeline_mut().start(0);
    for _ in 0..8 {
        extreme.stepped(120_000_000);
        extreme.timed_with_steps(2_000_000, Gpu::Elapsed(period + 120_000_000), 1);
    }
    assert_eq!(extreme.tick_interval(), 3, "60 Hz floor must cap interval at 3 (20 ticks/s)");
    extreme.set_display_rate(120);
    extreme.stepped(120_000_000);
    extreme.timed_with_steps(2_000_000, Gpu::Elapsed(120_000_000), 0);
    assert_eq!(extreme.tick_interval(), 6, "120 Hz floor must cap interval at 6 (20 ticks/s)");
    extreme.set_display_rate(30);
    assert_eq!(extreme.tick_interval(), 1, "sub-40 Hz display must clamp to interval 1 without panicking");

    let mut hz120 = super::Wet::default();
    let period120 = 1_000_000_000u64 / 120;
    hz120.set_display_rate(120);
    hz120.timeline_mut().start(0);
    for _ in 0..8 {
        hz120.stepped(18_000_000);
        hz120.timed_with_steps(1_000_000, Gpu::Elapsed(20_000_000), 1);
    }
    assert_eq!(hz120.tick_interval(), 3, "18 ms tick over 6.33 ms 120 Hz budget picks k=3 (40 ticks/s)");
    let mut now120 = 0u64;
    let mut ticks120 = 0u64;
    for _ in 0..120 {
        now120 += period120;
        let due = hz120.due_for(now120 + 4_000_000);
        ticks120 += due;
        for _ in 0..due { hz120.timeline_mut().advance(); }
    }
    assert_eq!(ticks120, 40, "120 Hz display at k=3 must advance exactly 40 ticks/s without dropping extra frames");
}

#[test]
fn paced_interval_counts_elapsed_display_slots_across_drains_jitter_rate_changes_and_abandons() {
    let ms = 1_000_000u64;
    let make_90hz_k3 = || {
        let mut wet = super::Wet::default();
        wet.set_display_rate(90);
        wet.timeline_mut().start(0);
        for _ in 0..16 {
            wet.stepped(21 * ms);
            wet.timed_with_steps(2 * ms, Gpu::Elapsed(24 * ms), 1);
        }
        assert_eq!((wet.tick_interval(), wet.strain()), (3, 2));
        wet
    };

    let mut drain = make_90hz_k3();
    let mut got = Vec::new();
    for &t in &[32 * ms, 72 * ms, 112 * ms, 152 * ms] {
        let due = drain.due_for(t);
        got.push(due);
        for _ in 0..due { drain.timeline_mut().advance(); }
    }
    assert_eq!(got, vec![1, 1, 1, 1], "draining 90 Hz k=3 turns 40 ms apart must run every turn");
    assert_eq!(drain.due_for(152 * ms), 0, "same-time reentry must not emit a second tick");
    assert_eq!(drain.due_for(140 * ms), 0, "non-monotonic earlier reentry must return zero");

    let mut early_late = make_90hz_k3();
    assert_eq!(early_late.due_for(10 * ms), 0, "call before first paper step must wait");
    assert_eq!(early_late.due_for(32 * ms), 1, "first due call after start must run immediately");
    early_late.timeline_mut().advance();
    assert_eq!(early_late.due_for(44 * ms), 0, "one 90 Hz slot after tick must wait");
    assert_eq!(early_late.due_for(55 * ms), 0, "two 90 Hz slots after tick must wait");
    assert_eq!(early_late.due_for(56 * ms), 1, "third 90 Hz slot after tick must run");
    early_late.timeline_mut().advance();
    assert_eq!(early_late.due_for(140 * ms), 1, "late call runs one tick and drops surplus paper");
    early_late.timeline_mut().advance();
    assert_eq!(early_late.due_for(140 * ms), 0, "surplus paper debt must not trigger reentry");

    let mut from_k1 = super::Wet::default();
    from_k1.set_display_rate(90);
    from_k1.timeline_mut().start(0);
    for _ in 0..8 {
        from_k1.stepped(2 * ms);
        from_k1.timed_with_steps(2 * ms, Gpu::Elapsed(4 * ms), 1);
    }
    assert_eq!(from_k1.tick_interval(), 1);
    assert_eq!(from_k1.due_for(20 * ms), 1);
    from_k1.timeline_mut().advance();
    for _ in 0..16 {
        from_k1.stepped(21 * ms);
        from_k1.timed_with_steps(2 * ms, Gpu::Elapsed(24 * ms), 1);
    }
    assert_eq!(from_k1.tick_interval(), 3);
    assert_eq!(from_k1.due_for(40 * ms), 0, "k=1 run must seed last running time for later k>1");
    assert_eq!(from_k1.due_for(45 * ms), 1, "three slots after k=1 run must admit k=3 tick");

    let mut k1_skip = super::Wet::default();
    k1_skip.set_display_rate(90);
    k1_skip.timeline_mut().start(0);
    for _ in 0..16 {
        k1_skip.stepped(ms);
        k1_skip.timed_with_steps(20 * ms, Gpu::Elapsed(2 * ms), 1);
    }
    assert_eq!((k1_skip.tick_interval(), k1_skip.strain()), (1, 2));
    assert_eq!(k1_skip.due_for(20 * ms), 1);
    k1_skip.timeline_mut().advance();
    assert_eq!(k1_skip.due_for(40 * ms), 0, "strained k=1 skip must not overwrite last running time");
    for _ in 0..16 {
        k1_skip.stepped(21 * ms);
        k1_skip.timed_with_steps(2 * ms, Gpu::Elapsed(24 * ms), 1);
    }
    assert_eq!(k1_skip.tick_interval(), 3);
    assert_eq!(k1_skip.due_for(56 * ms), 1, "slots must measure from 20 ms run, not 40 ms skip");

    let mut jittered = make_90hz_k3();
    let period90 = 1_000_000_000u64 / 90;
    let offsets: [i64; 6] = [-3_000_000, 3_000_000, -2_000_000, 2_000_000, -1_000_000, 1_000_000];
    let mut jitter_ticks = 0u64;
    for i in 1..=90u64 {
        let present = (i * period90 + 4 * ms).saturating_add_signed(offsets[(i as usize) % offsets.len()]);
        let due = jittered.due_for(present);
        jitter_ticks += due;
        for _ in 0..due { jittered.timeline_mut().advance(); }
    }
    assert_eq!(jitter_ticks, 30, "90 Hz k=3 with +-3 ms jitter must still hold 30 ticks/s");

    let mut switched = make_90hz_k3();
    assert_eq!(switched.due_for(32 * ms), 1);
    switched.timeline_mut().advance();
    switched.set_display_rate(120);
    assert_eq!(switched.tick_interval(), 4);
    assert_eq!(switched.due_for(58 * ms), 0, "120 Hz slot delta 3 < k=4 must wait");
    assert_eq!(switched.due_for(59 * ms), 1, "120 Hz slot delta 4 == k=4 must run");
    switched.timeline_mut().advance();
    switched.set_display_rate(60);
    assert_eq!(switched.tick_interval(), 2);
    assert_eq!(switched.due_for(83 * ms), 0, "60 Hz slot delta 1 < k=2 must wait");
    assert_eq!(switched.due_for(84 * ms), 1, "60 Hz slot delta 2 == k=2 must run");

    let mut rollback = make_90hz_k3();
    assert_eq!(rollback.due_for(32 * ms), 1);
    rollback.timeline_mut().advance();
    let saved_tl = *rollback.timeline_mut();
    rollback.begin();
    assert_eq!(rollback.due_for(72 * ms), 1);
    rollback.timeline_mut().advance();
    rollback.abandon();
    assert_eq!(*rollback.timeline_mut(), saved_tl, "abandon must restore last running decision time");
    assert_eq!(rollback.due_for(72 * ms), 1, "retry after abandon must still admit the tick");
    rollback.timeline_mut().advance();

    rollback.timeline_mut().stop();
    assert_eq!(rollback.due_for(120 * ms), 0, "stopped timeline must emit zero");
    rollback.timeline_mut().start(200 * ms);
    assert_eq!(rollback.due_for(220 * ms), 1, "first due tick after restart must run immediately");
    rollback.timeline_mut().advance();
    assert_eq!(rollback.due_for(242 * ms), 0, "slots after restart must measure from new origin");
    assert_eq!(rollback.due_for(254 * ms), 1, "third slot from new origin must run");

    let extent = [256, 256];
    let layer = paint_document(extent, "matched interval wet state");
    let t = target(&layer);
    let d0 = blue([128., 128.], 28.);
    let b0 = stroke_of(&layer, wash(), 1, &d0);

    let mut r_ref = pinned_renderer(Default::default()).unwrap();
    r_ref.wet.set_display_rate(60);
    submit_ready(&mut r_ref, FramePacket { dabs: &[d0], dab_batches: std::slice::from_ref(&b0), ..packet(layer.scene(), extent) }).unwrap();
    drain_gpu(&mut r_ref, layer.scene(), extent);
    let ref_base_steps = r_ref.wet.target(t).unwrap().layer.steps();

    let mut r_paced = pinned_renderer(Default::default()).unwrap();
    r_paced.wet.set_display_rate(90);
    submit_ready(&mut r_paced, FramePacket { dabs: &[d0], dab_batches: &[b0], ..packet(layer.scene(), extent) }).unwrap();
    drain_gpu(&mut r_paced, layer.scene(), extent);
    let paced_base_steps = r_paced.wet.target(t).unwrap().layer.steps();
    assert_eq!(ref_base_steps, paced_base_steps);

    let t0 = web_time::Instant::now() + Duration::from_secs(1);
    r_ref.wet.reanchor(t0);
    for step in 1..=4u64 {
        submit_wet_at(&mut r_ref, packet(layer.scene(), extent), t0 + Duration::from_millis(step * 17 - 4));
    }

    r_paced.wet.reanchor(t0);
    for _ in 0..16 {
        r_paced.wet.stepped_tiles(21 * ms, true, 1);
        r_paced.wet.timed_with_steps(2 * ms, Gpu::Elapsed(24 * ms), 1);
    }
    assert_eq!((r_paced.wet.tick_interval(), r_paced.wet.strain()), (3, 2));
    for &elapsed_ms in &[28u64, 68, 108, 148] {
        submit_wet_at(&mut r_paced, packet(layer.scene(), extent), t0 + Duration::from_millis(elapsed_ms));
    }

    assert_eq!(r_ref.wet.target(t).unwrap().layer.steps(), ref_base_steps + 4);
    assert_eq!(r_paced.wet.target(t).unwrap().layer.steps(), paced_base_steps + 4, "paced 90 Hz k=3 must advance all four ticks");
    assert_eq!(r_ref.wet.timeline_mut().paper(), r_paced.wet.timeline_mut().paper());
    assert!(history_fields(&r_ref, t) == history_fields(&r_paced, t), "wet state must stay bit-identical at matched input and paper ticks");
}

fn submit_wet_at(r: &mut WgpuRasterizer, frame: FramePacket<'_>, now: web_time::Instant) {
    r.wet_plan = r.plan_wet(frame, false);
    assert!(r.wet_plan.failure.is_none());
    assert!(r.reserve_wet());
    assert!(r.prepare_raster_restores(frame));
    r.begin_wet(frame, false);
    let mut enc = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let mut pos = 0usize;
    let total = frame.dab_batches.len();
    while pos <= total {
        r.run_wet(pos, frame, now, &mut enc).unwrap();
        pos += 1;
    }
    r.finish_wet(frame, now, &mut enc).unwrap();
    r.uploads.finish(&enc);
    enc.submit(&r.queue).unwrap();
    r.accept_wet();
    crate::test_support::complete_device(&r.device);
}

#[test]
fn per_tile_cost_model_demotes_only_at_down_and_recovers_on_smaller_wash() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let extent = [256, 256];
    let layer = paint_document(extent, "per tile ladder");
    let t1 = target(&layer);
    let style = wash();
    let non_tick = 4_666_666u64;

    let d1 = blue([96., 128.], 24.);
    let b1 = DabBatch { stroke_id: StrokeId(1), style: style.clone(), damage: d1.bounds(), ..batch(t1) };
    submit_ready(&mut r, FramePacket { dabs: &[d1], dab_batches: &[b1], ..packet(layer.scene(), extent) }).unwrap();
    drain_gpu(&mut r, layer.scene(), extent);
    r.wet.set_display_rate(60);

    for _ in 0..16 {
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
    }
    for _ in 0..12 {
        r.wet.stepped_tiles(30_000_000, true, 1);
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick + 30_000_000), 1);
    }
    assert!(r.wet.target(t1).unwrap().state.momentum, "heavy ticks never demote mid-stroke");
    assert_eq!(r.wet.tick_interval(), 3, "budgeted tick schedule spaces heavy full ticks during the stroke");

    let t0 = web_time::Instant::now() + Duration::from_secs(10);
    let d2 = blue([128., 128.], 24.);
    let s2 = DabBatch { stroke_id: StrokeId(2), style: style.clone(), damage: d2.bounds(), ..batch(t1) };
    submit_wet_at(&mut r, FramePacket { dabs: &[d2], dab_batches: &[s2], ..packet(layer.scene(), extent) }, t0);
    assert!(!r.wet.target(t1).unwrap().state.momentum, "over-budget full cost demotes at accepted Down");

    for _ in 0..16 {
        r.wet.stepped_tiles(2_000_000, false, 1);
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick + 2_000_000), 1);
    }
    let d3 = blue([144., 128.], 24.);
    let s3 = DabBatch { stroke_id: StrokeId(3), style: style.clone(), damage: d3.bounds(), ..batch(t1) };
    submit_wet_at(&mut r, FramePacket { dabs: &[d3], dab_batches: &[s3], ..packet(layer.scene(), extent) }, t0 + Duration::from_millis(17));
    assert!(!r.wet.target(t1).unwrap().state.momentum, "cheap 2 ms lattice ticks on the same 30 ms full footprint must never promote");

    for _ in 0..16 {
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
    }
    let s4 = DabBatch { stroke_id: StrokeId(4), style: style.clone(), damage: d3.bounds(), ..batch(t1) };
    submit_wet_at(&mut r, FramePacket { dabs: &[d3], dab_batches: &[s4], ..packet(layer.scene(), extent) }, t0 + Duration::from_millis(34));
    assert!(!r.wet.target(t1).unwrap().state.momentum, "idle zero-tick frames alone must never promote");

    let mut small = pinned_renderer(Default::default()).unwrap();
    let layer2 = paint_document(extent, "small wash after large");
    let t2 = target(&layer2);
    small.wet.set_display_rate(60);
    for _ in 0..16 {
        small.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
    }
    for _ in 0..16 {
        small.wet.stepped_tiles(20_000_000, true, 100);
    }
    let b_small = DabBatch { stroke_id: StrokeId(1), style: style.clone(), damage: d1.bounds(), ..batch(t2) };
    submit_ready(&mut small, FramePacket { dabs: &[d1], dab_batches: &[b_small], ..packet(layer2.scene(), extent) }).unwrap();
    drain_gpu(&mut small, layer2.scene(), extent);
    assert!(small.wet.target(t2).unwrap().state.momentum, "1-tile wash after 100-tile 20 ms wash predicts 0.2 ms and keeps full mode");

    let mut promo = pinned_renderer(Default::default()).unwrap();
    let layer3 = paint_document(extent, "30hz promote");
    let t3 = target(&layer3);
    let b_init = DabBatch { stroke_id: StrokeId(1), style: style.clone(), damage: d1.bounds(), ..batch(t3) };
    submit_ready(&mut promo, FramePacket { dabs: &[d1], dab_batches: &[b_init], ..packet(layer3.scene(), extent) }).unwrap();
    drain_gpu(&mut promo, layer3.scene(), extent);
    promo.wet.set_display_rate(60);
    for _ in 0..16 {
        promo.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
        promo.wet.stepped_tiles(20_000_000, true, 1);
    }
    let s_demote = DabBatch { stroke_id: StrokeId(2), style: style.clone(), damage: d2.bounds(), ..batch(t3) };
    submit_wet_at(&mut promo, FramePacket { dabs: &[d2], dab_batches: &[s_demote], ..packet(layer3.scene(), extent) }, t0);
    assert!(!promo.wet.target(t3).unwrap().state.momentum);

    promo.wet.set_display_rate(30);
    assert!(!promo.wet.target(t3).unwrap().state.momentum, "display rate change waits for next Down to promote");
    let s_promote = DabBatch { stroke_id: StrokeId(3), style, damage: d3.bounds(), ..batch(t3) };
    submit_wet_at(&mut promo, FramePacket { dabs: &[d3], dab_batches: &[s_promote], ..packet(layer3.scene(), extent) }, t0 + Duration::from_millis(34));
    assert!(promo.wet.target(t3).unwrap().state.momentum, "20 ms full fits 0.8x of 28.6 ms 30 Hz budget and promotes at Down");
}

#[test]
fn cost_ladder_gpu_skips_coarse_on_momentum_off_and_zeroes_velocity_on_resume() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let extent = [256, 256];
    let layer = paint_document(extent, "cost ladder gpu");
    let target = target(&layer);
    let mut style = wash();
    style.transport.as_mut().unwrap().water_load = 1.0;
    let non_tick = 2_000_000u64;

    let seed = blue([96., 128.], 28.);
    let s0 = DabBatch { stroke_id: StrokeId(1), style: style.clone(), damage: seed.bounds(), ..batch(target) };
    held_mark(&mut r, &layer, extent, seed, s0, true);
    drain_gpu(&mut r, layer.scene(), extent);

    let t0 = web_time::Instant::now() + Duration::from_secs(10);
    r.wet.timeline_mut().stop();
    let mut d1 = blue([96., 128.], 28.);
    d1.motion = [16., 0.];
    let mut d2 = blue([128., 128.], 28.);
    d2.motion = [16., 0.];
    let s1_dabs = [d1, d2];
    let s1 = DabBatch {
        stroke_id: StrokeId(2),
        first_dab: 0,
        dab_count: 2,
        first_stroke_dab: 0,
        stroke_end: true,
        style: style.clone(),
        damage: d1.bounds().union(d2.bounds()),
        ..batch(target)
    };
    submit_wet_at(&mut r, FramePacket { dabs: &s1_dabs, dab_batches: &[s1], ..packet(layer.scene(), extent) }, t0);
    submit_wet_at(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(layer.scene(), extent) }, t0 + Duration::from_nanos(16_666_667));
    assert!(r.wet.target(target).unwrap().state.momentum);
    assert!(r.wet.target(target).unwrap().layer.coarse_is_moving(), "full model stroke must drive coarse flow");
    let u_peak_s1 = float_pixels(&r, r.wet.target(target).unwrap().layer.coarse.u_texture())
        .into_iter().map(|p| p[0].abs().max(p[1].abs())).fold(0f32, f32::max);
    assert!(u_peak_s1 > 0.1, "full model stroke must build non-zero GPU coarse velocity: {u_peak_s1}");

    r.wet.set_display_rate(120);
    for _ in 0..16 {
        r.wet.timed_with_steps(1_000_000, Gpu::Elapsed(non_tick), 0);
        r.wet.stepped_tiles(8_000_000, true, 1);
    }
    assert!(r.wet.target(target).unwrap().state.momentum, "overload waits for next pen-down");

    let mut d3 = ink([144., 128.], 28., [0.9, 0.1, 0.1, 1.]);
    d3.motion = [18., 0.];
    let s2 = DabBatch {
        stroke_id: StrokeId(3),
        first_dab: 0,
        dab_count: 1,
        first_stroke_dab: 0,
        stroke_end: true,
        style: style.clone(),
        damage: d3.bounds(),
        ..batch(target)
    };
    r.wet.timeline_mut().stop();
    submit_wet_at(&mut r, FramePacket { dabs: &[d3], dab_batches: &[s2], ..packet(layer.scene(), extent) }, t0 + Duration::from_millis(40));
    assert!(!r.wet.target(target).unwrap().state.momentum, "next pen-down after 8 ms full over 6.33 ms 120 Hz budget disables momentum");
    assert_eq!(r.wet.tick_interval(), 1, "momentum-off uses lattice cost so contact rate holds");
    assert!(!r.wet.target(target).unwrap().layer.coarse_is_moving(), "momentum-off skips pushing coarse forces");
    let px = live_pixels(&r, target, [0, 0]);
    assert!(at(&px, [144, 128])[3] > 0.05, "momentum-off stroke still paints and displays");

    r.wet.set_display_rate(60);
    for _ in 0..16 {
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
        r.wet.stepped_tiles(2_000_000, false, 1);
    }
    assert!(!r.wet.target(target).unwrap().state.momentum, "clear frames must not re-enable momentum mid-stroke");

    let d4 = blue([128., 128.], 24.);
    let s3 = DabBatch {
        stroke_id: StrokeId(4),
        first_dab: 0,
        dab_count: 1,
        first_stroke_dab: 0,
        stroke_end: true,
        style,
        damage: d4.bounds(),
        ..batch(target)
    };
    r.wet.timeline_mut().stop();
    submit_wet_at(&mut r, FramePacket { dabs: &[d4], dab_batches: &[s3], ..packet(layer.scene(), extent) }, t0 + Duration::from_millis(60));
    assert!(r.wet.target(target).unwrap().state.momentum, "next pen-down where measured 8 ms full fits 0.8x of 14.67 ms 60 Hz budget restores full model");
    assert!(!r.wet.target(target).unwrap().layer.coarse_is_moving(), "zero-motion stroke after resume must start coarse velocity at zero");
    let u_peak_s3 = float_pixels(&r, r.wet.target(target).unwrap().layer.coarse.u_texture())
        .into_iter().map(|p| p[0].abs().max(p[1].abs())).fold(0f32, f32::max);
    assert_eq!(u_peak_s3, 0.0, "re-enabling momentum must zero GPU coarse velocity texture: {u_peak_s3}");
}

#[test]
fn abandoned_promotion_and_retry_match_clean_submission_including_capture_and_redo() {
    let extent = [256, 256];
    let style = wash();
    let non_tick = 2_000_000u64;

    let setup = |name: &str| {
        let mut r = pinned_renderer(Default::default()).unwrap();
        let t0 = web_time::Instant::now() + Duration::from_secs(10);
        let layer = paint_document(extent, name);
        let t = target(&layer);
        let seed = blue([96., 128.], 28.);
        let s0 = DabBatch { stroke_id: StrokeId(1), style: style.clone(), damage: seed.bounds(), ..batch(t) };
        held_mark(&mut r, &layer, extent, seed, s0, true);
        drain_gpu(&mut r, layer.scene(), extent);

        r.wet.timeline_mut().stop();
        let mut d1 = blue([96., 128.], 28.);
        d1.motion = [18., 0.];
        let mut d2 = blue([128., 128.], 28.);
        d2.motion = [18., 0.];
        let s1 = DabBatch {
            stroke_id: StrokeId(2),
            first_dab: 0,
            dab_count: 2,
            first_stroke_dab: 0,
            stroke_end: true,
            style: style.clone(),
            damage: d1.bounds().union(d2.bounds()),
            ..batch(t)
        };
        submit_wet_at(&mut r, FramePacket { dabs: &[d1, d2], dab_batches: &[s1], ..packet(layer.scene(), extent) }, t0);
        submit_wet_at(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(layer.scene(), extent) }, t0 + Duration::from_nanos(16_666_667));
        assert!(float_pixels(&r, r.wet.target(t).unwrap().layer.coarse.u_texture()).iter().any(|p| p[0].abs() > 0.05));

        r.wet.set_display_rate(120);
        for _ in 0..16 {
            r.wet.timed_with_steps(1_000_000, Gpu::Elapsed(non_tick), 0);
            r.wet.stepped_tiles(8_000_000, true, 1);
        }
        let d3 = ink([144., 128.], 20., [0.8, 0.2, 0.2, 1.]);
        let s2 = DabBatch { stroke_id: StrokeId(3), style: style.clone(), damage: d3.bounds(), ..batch(t) };
        r.wet.timeline_mut().stop();
        submit_wet_at(&mut r, FramePacket { dabs: &[d3], dab_batches: &[s2], ..packet(layer.scene(), extent) }, t0 + Duration::from_millis(40));
        assert!(!r.wet.target(t).unwrap().state.momentum);

        r.wet.set_display_rate(60);
        for _ in 0..16 {
            r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
            r.wet.stepped_tiles(2_000_000, false, 1);
        }
        r.wet.timeline_mut().stop();
        (r, layer, t)
    };

    let (mut clean, mut clean_doc, tc) = setup("clean promote");
    let (mut retried, mut retry_doc, tr) = setup("abandoned promote");

    let d4 = ink([120., 128.], 24., [0.1, 0.7, 0.2, 1.]);
    let s3_clean = DabBatch { stroke_id: StrokeId(4), style: style.clone(), damage: d4.bounds(), ..batch(tc) };
    let s3_retry = DabBatch { stroke_id: StrokeId(4), style, damage: d4.bounds(), ..batch(tr) };

    let before_clean = clean_doc.clone();
    let before_retry = retry_doc.clone();

    let redo_clean = RasterRevision::pending();
    paint_mut(&mut clean_doc).raster = redo_clean.clone();
    submit_ready(&mut clean, FramePacket { dabs: &[d4], dab_batches: &[s3_clean], ..packet(clean_doc.scene(), extent) }).unwrap();
    drain_gpu(&mut clean, clean_doc.scene(), extent);
    let deadline = Instant::now() + DEADLINE;
    while redo_clean.try_data().is_none() {
        assert!(Instant::now() < deadline, "clean capture must complete");
        clean.wet.timeline_mut().stop();
        std::thread::sleep(Duration::from_millis(5));
        idle_in(&mut clean, &clean_doc, extent);
    }
    assert!(redo_clean.wait_data().is_ok());

    let abandoned_rev = RasterRevision::pending();
    paint_mut(&mut retry_doc).raster = abandoned_rev.clone();
    retried.test.discard_frame = true;
    submit_ready(&mut retried, FramePacket { dabs: &[d4], dab_batches: std::slice::from_ref(&s3_retry), ..packet(retry_doc.scene(), extent) }).unwrap();
    assert!(!retried.test.discard_frame);
    assert!(abandoned_rev.failed(), "abandoned frame fails its pending revision");
    assert!(!retried.wet.target(tr).unwrap().state.momentum, "abandoned promotion must roll back per-wash momentum");

    let redo_retry = RasterRevision::pending();
    paint_mut(&mut retry_doc).raster = redo_retry.clone();
    retried.wet.timeline_mut().stop();
    submit_ready(&mut retried, FramePacket { dabs: &[d4], dab_batches: &[s3_retry], ..packet(retry_doc.scene(), extent) }).unwrap();
    drain_gpu(&mut retried, retry_doc.scene(), extent);
    let deadline = Instant::now() + DEADLINE;
    while redo_retry.try_data().is_none() {
        assert!(Instant::now() < deadline, "retried capture must complete");
        retried.wet.timeline_mut().stop();
        std::thread::sleep(Duration::from_millis(5));
        idle_in(&mut retried, &retry_doc, extent);
    }
    assert!(redo_retry.wait_data().is_ok());
    assert!(retried.wet.target(tr).unwrap().state.momentum, "retried Down must promote cleanly");

    let u_clean = float_pixels(&clean, clean.wet.target(tc).unwrap().layer.coarse.u_texture());
    let u_retry = float_pixels(&retried, retried.wet.target(tr).unwrap().layer.coarse.u_texture());
    assert!(u_retry.iter().all(|p| p[0] == 0.0 && p[1] == 0.0), "retried promotion must still zero GPU coarse velocity");
    assert_eq!(u_clean, u_retry);
    let shown_clean = live_pixels(&clean, tc, [0, 0]);
    let shown_retry = live_pixels(&retried, tr, [0, 0]);
    assert_eq!(shown_clean, shown_retry);

    let mut redo_results = Vec::new();
    for (r, before, after, tgt) in [
        (&mut clean, &before_clean, &clean_doc, tc),
        (&mut retried, &before_retry, &retry_doc, tr),
    ] {
        for rev in [before, after] {
            crate::test_support::submit_settled(r, FramePacket {
                restore_rasters: &[(tgt, paint(rev).raster.clone())],
                ..packet(rev.scene(), extent)
            });
        }
        redo_results.push(stored_pixels(r, tgt, [0, 0]));
    }
    let clean_err = difference(&redo_results[0], &shown_clean);
    assert!(clean_err <= STORED, "clean Redo must match captured pixels within storage quantization: err={clean_err}");
    assert_eq!(redo_results[0], redo_results[1], "abandoned promotion + retry Redo pixels must match clean submission byte-for-byte");
}

#[test]
fn down_decides_level_and_due_count_together_before_early_coarse_and_finish() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let extent = [256, 256];
    let layer = paint_document(extent, "down boundary order");
    let t = target(&layer);
    let style = wash();
    let non_tick = 4_666_666u64;

    let mut d1 = blue([64., 128.], 24.);
    d1.motion = [14., 0.];
    let s1 = DabBatch { stroke_id: StrokeId(1), style: style.clone(), damage: d1.bounds(), ..batch(t) };
    submit_ready(&mut r, FramePacket { dabs: &[d1], dab_batches: &[s1], ..packet(layer.scene(), extent) }).unwrap();
    drain_gpu(&mut r, layer.scene(), extent);

    let t0 = web_time::Instant::now() + Duration::from_secs(10);
    r.wet.timeline_mut().stop();
    let d_anchor = blue([64., 128.], 24.);
    let b_anchor = DabBatch { stroke_id: StrokeId(2), first_stroke_dab: 0, stroke_end: true, style: style.clone(), damage: d_anchor.bounds(), ..batch(t) };
    submit_wet_at(&mut r, FramePacket { dabs: &[d_anchor], dab_batches: &[b_anchor], ..packet(layer.scene(), extent) }, t0);
    let steps_at_anchor = r.wet.target(t).unwrap().layer.steps();

    r.wet.set_display_rate(60);
    for _ in 0..16 {
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
        r.wet.stepped_tiles(16_750_000, true, 1);
    }
    assert_eq!(r.wet.tick_interval(), 2, "16.75 ms over 12 ms budget spaces full ticks to k=2");

    let t1 = t0 + Duration::from_nanos(16_666_667);
    submit_wet_at(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(layer.scene(), extent) }, t1);
    assert_eq!(r.wet.target(t).unwrap().layer.steps(), steps_at_anchor + 1, "first paced tick at t1 runs and resets frame gap");
    assert_eq!(r.wet.tick_interval(), 2);

    let d2 = ink([176., 128.], 24., [0.9, 0.1, 0.1, 1.]);
    let s2 = DabBatch { stroke_id: StrokeId(3), style: style.clone(), damage: d2.bounds(), ..batch(t) };
    let frame = FramePacket { dabs: &[d2], dab_batches: &[s2], ..packet(layer.scene(), extent) };
    r.wet_plan = r.plan_wet(frame, false);
    assert!(r.wet_plan.failure.is_none());
    assert!(r.reserve_wet());
    r.begin_wet(frame, false);
    let mut enc = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let present_t2 = t0 + Duration::from_nanos(33_333_334);
    r.run_wet(0, frame, present_t2, &mut enc).unwrap();
    assert!(!r.wet.target(t).unwrap().state.momentum, "Down demoted before deciding due ticks");
    assert!(!r.wet.target(t).unwrap().layer.coarse_is_moving(), "demoted Down must not collect or step coarse");
    let steps_before_finish = r.wet.target(t).unwrap().layer.steps();
    r.finish_wet(frame, present_t2, &mut enc).unwrap();
    let steps_after_finish = r.wet.target(t).unwrap().layer.steps();
    assert_eq!(steps_after_finish, steps_before_finish + 1, "post-Down lattice schedule k=1 executes 1 lattice tick cleanly without pre-Down/post-Down split");
    r.uploads.finish(&enc);
    enc.submit(&r.queue).unwrap();
    r.accept_wet();
    crate::test_support::complete_device(&r.device);

    r.wet.set_display_rate(30);
    for _ in 0..16 {
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
        r.wet.stepped_tiles(2_000_000, false, 1);
    }
    let mut d3 = ink([120., 128.], 24., [0.1, 0.8, 0.1, 1.]);
    d3.motion = [16., 0.];
    let s3 = DabBatch { stroke_id: StrokeId(4), style, damage: d3.bounds(), ..batch(t) };
    let promo_frame = FramePacket { dabs: &[d3], dab_batches: &[s3], ..packet(layer.scene(), extent) };
    r.wet_plan = r.plan_wet(promo_frame, false);
    assert!(r.wet_plan.failure.is_none());
    assert!(r.reserve_wet());
    r.begin_wet(promo_frame, false);
    let mut enc_p = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let present_t3 = t0 + Duration::from_nanos(50_000_000);
    r.run_wet(0, promo_frame, present_t3, &mut enc_p).unwrap();
    assert!(r.wet.target(t).unwrap().state.momentum, "Down promoted before collecting forces and deciding due ticks");
    assert!(r.wet.target(t).unwrap().coarse_done_this_frame, "promoted Down must run early coarse flow before inject on the same due decision");
    r.finish_wet(promo_frame, present_t3, &mut enc_p).unwrap();
    assert_eq!(r.wet.target(t).unwrap().layer.steps(), steps_after_finish + 1, "finish consumes the same cached due count without re-running coarse flow");
    r.uploads.finish(&enc_p);
    r.wet.abandon();
}

#[test]
fn interleaved_aba_down_demotion_preserves_layer_a_forces_level_and_pixels() {
    let extent = [256, 256];
    let style = wash();
    let non_tick = 4_666_666u64;

    let make_doc = || {
        let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let (_, ta) = crate::test_support::add_paint(&mut artwork, "Layer A", extent);
        let (_, tb) = crate::test_support::add_paint(&mut artwork, "Layer B", extent);
        (Document::from_artwork(artwork).unwrap(), ta, tb)
    };

    let run_case = |interleave_b: bool| {
        let mut r = pinned_renderer(Default::default()).unwrap();
        let t0 = web_time::Instant::now() + Duration::from_secs(10);
        let (mut doc, ta, tb) = make_doc();
        r.wet.set_display_rate(60);

        let mut a1 = blue([80., 128.], 24.);
        a1.motion = [16., 0.];
        let ba1 = DabBatch { stroke_id: StrokeId(1), stroke_end: false, style: style.clone(), damage: a1.bounds(), ..batch(ta) };
        submit_ready(&mut r, FramePacket { dabs: &[a1], dab_batches: &[ba1], ..packet(doc.scene(), extent) }).unwrap();
        drain_gpu(&mut r, doc.scene(), extent);
        assert!(r.wet.target(ta).unwrap().state.momentum);
        let stroke_speed = |r: &WgpuRasterizer| r.wet.target(ta).unwrap().strokes[&StrokeId(1)].last_patch.unwrap().speed;
        let first_speed = stroke_speed(&r);
        assert!(first_speed > 0.0);

        for _ in 0..16 {
            r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
            r.wet.stepped_tiles(18_000_000, true, 1);
        }

        if interleave_b {
            let mut b1 = ink([160., 128.], 24., [0.9, 0.1, 0.1, 1.]);
            b1.motion = [-16., 0.];
            let bb1 = DabBatch { stroke_id: StrokeId(10), stroke_end: true, style: style.clone(), damage: b1.bounds(), ..batch(tb) };
            r.wet.timeline_mut().stop();
            submit_ready(&mut r, FramePacket { dabs: &[b1], dab_batches: &[bb1], ..packet(doc.scene(), extent) }).unwrap();
            drain_gpu(&mut r, doc.scene(), extent);
            assert!(!r.wet.target(tb).unwrap().state.momentum, "Down on layer B demotes layer B");
            assert!(r.wet.target(ta).unwrap().state.momentum, "Down on layer B must keep layer A in full mode");
            assert_eq!(stroke_speed(&r), first_speed, "Down on layer B must preserve layer A stroke speed");
            assert!(r.wet.target(ta).unwrap().layer.coarse_is_moving(), "Down on layer B must preserve layer A queued forces");
        }

        let mut a2 = blue([112., 128.], 24.);
        a2.motion = [16., 0.];
        let ba2 = DabBatch { stroke_id: StrokeId(1), first_stroke_dab: 1, stroke_end: true, style: style.clone(), damage: a2.bounds(), ..batch(ta) };
        r.wet.timeline_mut().stop();
        submit_wet_at(&mut r, FramePacket { dabs: &[a2], dab_batches: &[ba2], ..packet(doc.scene(), extent) }, t0);

        for tick in 0..3 {
            let mut enc = crate::submission::CommandEncoder::new(&r.device, &Default::default());
            r.wet.target_mut(ta).unwrap().layer.step(&mut enc, &mut r.uploads, super::timeline::Tick { grow: tick == 0 }).unwrap();
            r.uploads.finish(&enc);
            enc.submit(&r.queue).unwrap();
            let _ = r.device.poll(wgpu::PollType::wait_indefinitely());
        }
        r.wet.reset(ta);
        r.wet.timeline_mut().stop();
        paint_mut(&mut doc).raster = RasterRevision::pending();
        submit_wet_at(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(doc.scene(), extent) }, t0 + Duration::from_millis(20));
        let u_a = float_pixels(&r, r.wet.target(ta).unwrap().layer.coarse.u_texture());
        let px_a = live_pixels(&r, ta, [0, 0]);
        (u_a, px_a)
    };

    let alone = run_case(false);
    let interleaved = run_case(true);
    assert_eq!(alone, interleaved, "interleaved A/B/A with B demoting must match A alone bit-for-bit at equal paper ticks");
}

#[test]
fn interleaved_aba_same_tick_packet_matches_across_b_positions() {
    let extent = [256, 256];
    let style = wash();
    let non_tick = 4_666_666u64;

    let run = |full_cost_ns: u64, b_pos: usize| {
        let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let (_, ta) = crate::test_support::add_paint(&mut artwork, "Layer A", extent);
        let (_, tb) = crate::test_support::add_paint(&mut artwork, "Layer B", extent);
        let doc = Document::from_artwork(artwork).unwrap();
        let mut r = pinned_renderer(Default::default()).unwrap();
        let t0 = web_time::Instant::now() + Duration::from_secs(10);
        let t1 = t0 + Duration::from_nanos(16_666_667);

        let seed_a = blue([72., 128.], 24.);
        let seed_b = ink([180., 128.], 24., [0.8, 0.2, 0.2, 1.]);
        let seed_dabs = [seed_a, seed_b];
        let seed_batches = [
            DabBatch { stroke_id: StrokeId(1), first_dab: 0, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: style.clone(), damage: seed_a.bounds(), ..batch(ta) },
            DabBatch { stroke_id: StrokeId(10), first_dab: 1, dab_count: 1, first_stroke_dab: 0, stroke_end: false, style: style.clone(), damage: seed_b.bounds(), ..batch(tb) },
        ];
        submit_ready(&mut r, FramePacket { dabs: &seed_dabs, dab_batches: &seed_batches, ..packet(doc.scene(), extent) }).unwrap();
        drain_gpu(&mut r, doc.scene(), extent);

        r.wet.set_display_rate(60);
        r.wet.timeline_mut().stop();
        let anchor_a = blue([80., 128.], 24.);
        let anchor_b = DabBatch { stroke_id: StrokeId(1), first_dab: 0, dab_count: 1, first_stroke_dab: 1, stroke_end: false, style: style.clone(), damage: anchor_a.bounds(), ..batch(ta) };
        submit_wet_at(&mut r, FramePacket { dabs: &[anchor_a], dab_batches: &[anchor_b], ..packet(doc.scene(), extent) }, t0);

        for _ in 0..16 {
            r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
            r.wet.stepped_tiles(full_cost_ns, true, 1);
        }

        let mut a1 = blue([96., 128.], 24.);
        a1.motion = [16., 0.];
        let mut a2 = blue([128., 128.], 24.);
        a2.motion = [14., 8.];
        let mut b1 = ink([164., 128.], 24., [0.8, 0.2, 0.2, 1.]);
        b1.motion = [-12., 0.];

        let mut dabs = Vec::with_capacity(3);
        let mut batches = Vec::with_capacity(3);
        let ba1 = |i| DabBatch { stroke_id: StrokeId(1), first_dab: i, dab_count: 1, first_stroke_dab: 2, stroke_end: true, style: style.clone(), damage: a1.bounds(), ..batch(ta) };
        let ba2 = |i| DabBatch { stroke_id: StrokeId(2), first_dab: i, dab_count: 1, first_stroke_dab: 0, stroke_end: true, style: style.clone(), damage: a2.bounds(), ..batch(ta) };
        let bb1 = |i| DabBatch { stroke_id: StrokeId(10), first_dab: i, dab_count: 1, first_stroke_dab: 1, stroke_end: true, style: style.clone(), damage: b1.bounds(), ..batch(tb) };
        match b_pos {
            0 => {
                dabs.extend([b1, a1, a2]);
                batches.extend([bb1(0), ba1(1), ba2(2)]);
            }
            1 => {
                dabs.extend([a1, b1, a2]);
                batches.extend([ba1(0), bb1(1), ba2(2)]);
            }
            _ => {
                dabs.extend([a1, a2, b1]);
                batches.extend([ba1(0), ba2(1), bb1(2)]);
            }
        }
        submit_wet_at(&mut r, FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }, t1);
        let mom = r.wet.target(ta).unwrap().state.momentum;
        let u_a = float_pixels(&r, r.wet.target(ta).unwrap().layer.coarse.u_texture());
        let px_a = live_pixels(&r, ta, [0, 0]);
        (mom, u_a, px_a)
    };

    let demote_before = run(18_000_000, 0);
    let demote_between = run(18_000_000, 1);
    let demote_after = run(18_000_000, 2);
    assert!(!demote_before.0, "18 ms full cost must demote A on same-tick packet Down");
    assert_eq!(demote_before, demote_between, "B between A1 and A2 must match B before [A1, A2]");
    assert_eq!(demote_before, demote_after, "B after [A1, A2] must match B before [A1, A2]");

    let full_before = run(4_000_000, 0);
    let full_between = run(4_000_000, 1);
    let full_after = run(4_000_000, 2);
    assert!(full_before.0, "4 ms full cost keeps A in full mode");
    assert_eq!(full_before, full_between, "full-mode B between A1 and A2 must match B before");
    assert_eq!(full_before, full_after, "full-mode B after [A1, A2] must match B before");
}

#[test]
fn renderer_without_timestamp_queries_demotes_under_sustained_late_gpu_completions() {
    let omit = wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::TIMESTAMP_QUERY_INSIDE_ENCODERS;
    let mut r = WgpuRasterizer::native_headless_without(Default::default(), omit).unwrap();
    assert!(!r.device.features().contains(wgpu::Features::TIMESTAMP_QUERY));
    let extent = [256, 256];
    let layer = paint_document(extent, "no timestamps");
    let t = target(&layer);
    let style = wash();
    let t0 = web_time::Instant::now() + Duration::from_secs(10);

    let mut d1 = blue([96., 128.], 24.);
    d1.motion = [16., 0.];
    let s1 = DabBatch { stroke_id: StrokeId(1), stroke_end: false, style: style.clone(), damage: d1.bounds(), ..batch(t) };
    submit_ready(&mut r, FramePacket { dabs: &[d1], dab_batches: &[s1], ..packet(layer.scene(), extent) }).unwrap();
    drain_gpu(&mut r, layer.scene(), extent);
    r.wet.set_display_rate(60);
    assert!(r.wet.target(t).unwrap().state.momentum);

    for _ in 0..8 {
        let done = Arc::new(OnceLock::new());
        let begun = web_time::Instant::now();
        r.wet.submitted_frame(begun, Timing::Completion(done.clone()));
        let sub = web_time::Instant::now();
        let _ = done.set(sub + Duration::from_millis(4));
        r.wet.observe(Vec::new(), sub + Duration::from_millis(5));
    }

    r.wet.timeline_mut().stop();
    let d1b = blue([104., 128.], 24.);
    let s1b = DabBatch { stroke_id: StrokeId(1), first_stroke_dab: 1, stroke_end: true, style: style.clone(), damage: d1b.bounds(), ..batch(t) };
    submit_wet_at(&mut r, FramePacket { dabs: &[d1b], dab_batches: &[s1b], ..packet(layer.scene(), extent) }, t0);

    submit_wet_at(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(layer.scene(), extent) }, t0 + Duration::from_nanos(16_666_667));
    let done = Arc::new(OnceLock::new());
    let begun = web_time::Instant::now();
    r.wet.submitted_frame(begun, Timing::Completion(done.clone()));
    let sub = web_time::Instant::now();
    r.wet.observe(Vec::new(), sub + Duration::from_millis(14));
    assert_eq!(r.wet.step_costs(), 0, "early overdue poll at +14 ms must keep receipt without recording fake 16.67 ms cost");
    r.wet.observe(Vec::new(), sub + Duration::from_millis(20));
    assert_eq!(r.wet.step_costs(), 0, "second poll before completion must still keep receipt unrecorded");

    let _ = done.set(sub + Duration::from_millis(40));
    r.wet.observe(Vec::new(), sub + Duration::from_millis(41));
    assert_eq!(r.wet.step_costs(), 1, "delivery at +40 ms must record true elapsed tick cost");
    assert!(r.wet.target(t).unwrap().state.momentum, "late completion holds full mode until Down");

    let mut d2 = ink([144., 128.], 24., [0.9, 0.1, 0.1, 1.]);
    d2.motion = [18., 0.];
    let s2 = DabBatch { stroke_id: StrokeId(2), style, damage: d2.bounds(), ..batch(t) };
    r.wet.timeline_mut().stop();
    submit_wet_at(&mut r, FramePacket { dabs: &[d2], dab_batches: &[s2], ..packet(layer.scene(), extent) }, t0 + Duration::from_millis(60));
    assert!(!r.wet.target(t).unwrap().state.momentum, "delivered 40 ms completion through Wet::observe must demote at next Down");
    assert!(!r.wet.target(t).unwrap().layer.coarse_is_moving(), "demoted wash without timestamps must skip coarse forces");
}

#[test]
fn budgeted_scheduler_skipped_tick_contact_frame_injects_and_displays_dabs() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let extent = [256, 256];
    let layer = paint_document(extent, "budgeted skip contact");
    let target = target(&layer);
    let style = wash();
    let non_tick = 4_666_666u64;
    let t0 = web_time::Instant::now() + Duration::from_secs(10);

    let first = blue([48., 48.], 24.);
    let b1 = DabBatch {
        stroke_id: StrokeId(1),
        first_dab: 0,
        dab_count: 1,
        first_stroke_dab: 0,
        stroke_end: false,
        style: style.clone(),
        damage: first.bounds(),
        ..batch(target)
    };
    submit_ready(&mut r, FramePacket { dabs: &[first], dab_batches: &[b1], ..packet(layer.scene(), extent) }).unwrap();
    drain_gpu(&mut r, layer.scene(), extent);

    r.wet.set_display_rate(60);
    r.wet.timeline_mut().stop();
    let anchor = blue([56., 48.], 24.);
    let b_anchor = DabBatch {
        stroke_id: StrokeId(1),
        first_dab: 0,
        dab_count: 1,
        first_stroke_dab: 1,
        stroke_end: false,
        style: style.clone(),
        damage: anchor.bounds(),
        ..batch(target)
    };
    submit_wet_at(&mut r, FramePacket { dabs: &[anchor], dab_batches: &[b_anchor], ..packet(layer.scene(), extent) }, t0);
    let steps_anchor = r.wet.target(target).unwrap().layer.steps();

    for _ in 0..16 {
        r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
        r.wet.stepped_tiles(24_000_000, true, 1);
    }
    assert_eq!(r.wet.tick_interval(), 2);

    let tick_frame_dab = blue([96., 48.], 24.);
    let b2 = DabBatch {
        stroke_id: StrokeId(1),
        first_dab: 0,
        dab_count: 1,
        first_stroke_dab: 2,
        stroke_end: false,
        style: style.clone(),
        damage: tick_frame_dab.bounds(),
        ..batch(target)
    };
    let t1 = t0 + Duration::from_nanos(16_666_667);
    submit_wet_at(&mut r, FramePacket { dabs: &[tick_frame_dab], dab_batches: &[b2], ..packet(layer.scene(), extent) }, t1);
    let steps_after_tick = r.wet.target(target).unwrap().layer.steps();
    assert_eq!(steps_after_tick, steps_anchor + 1);

    let skipped_dab = ink([192., 192.], 28., [0.9, 0.1, 0.1, 1.]);
    let b3 = DabBatch {
        stroke_id: StrokeId(1),
        first_dab: 0,
        dab_count: 1,
        first_stroke_dab: 3,
        stroke_end: true,
        style,
        damage: skipped_dab.bounds(),
        ..batch(target)
    };
    assert_eq!(at(&live_pixels(&r, target, [0, 0]), [192, 192])[3], 0.);
    let t2 = t0 + Duration::from_nanos(33_333_334);
    submit_wet_at(&mut r, FramePacket { dabs: &[skipped_dab], dab_batches: &[b3], ..packet(layer.scene(), extent) }, t2);
    assert_eq!(r.wet.target(target).unwrap().layer.steps(), steps_after_tick, "skipped-tick frame must present without stepping");
    let shown = at(&live_pixels(&r, target, [0, 0]), [192, 192]);
    assert!(shown[3] > 0., "skipped-tick contact frame must still inject and display its dab");

    let t3 = t0 + Duration::from_nanos(50_000_001);
    submit_wet_at(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(layer.scene(), extent) }, t3);
    assert_eq!(r.wet.target(target).unwrap().layer.steps(), steps_after_tick + 1, "following frame resumes ticking without starving");
    assert_eq!(at(&live_pixels(&r, target, [0, 0]), [192, 192]), shown, "the resumed tick owes the dab nothing");
}

#[test]
fn spacing_invariant_coarse_force_and_stationary_stop_deceleration() {
    let extent = [512, 512];
    let layer = paint_document(extent, "s16 flick spacing and stop");
    let target = target(&layer);
    let style = wash();

    let run_flick = |substeps: usize, include_stop: bool| {
        let mut r = pinned_renderer(Default::default()).unwrap();
        let mut puddle = blue([256., 256.], 220.);
        puddle.flow = 1.0;
        puddle.previous_contact[0] = 1. / 240.;
        let seed = [puddle; 32];
        let mut seed_style = style.clone();
        seed_style.diameter = 440.;
        let seed_batch = DabBatch {
            stroke_id: StrokeId(1),
            first_dab: 0,
            dab_count: seed.len() as u32,
            first_stroke_dab: 0,
            stroke_end: true,
            style: seed_style,
            damage: layer_core::Rect { min: layer_core::Point { x: 0.0, y: 0.0 }, max: layer_core::Point { x: 512.0, y: 512.0 } },
            ..batch(target)
        };
        submit_ready(&mut r, FramePacket { dabs: &seed, dab_batches: &[seed_batch], commit_rasters: false, ..packet(layer.scene(), extent) }).unwrap();

        let mut pts = Vec::new();
        let (mut x, mut y) = (112.0f32, 288.0f32);
        pts.push((x, y, 0.7f32));
        for _ in 0..8 {
            x += 15.5;
            y -= 7.5;
            pts.push((x, y, 0.7));
        }
        for _ in 0..8 {
            x += 16.2;
            y -= 5.8;
            pts.push((x, y, 0.7));
        }
        if include_stop {
            for p in [0.70f32, 0.48, 0.25, 0.03] {
                pts.push((x, y, p));
            }
        }

        let mut down = blue([pts[0].0, pts[0].1], 80.);
        down.flow = 1.;
        down.contact[0] = 0.7;
        let mut flick_style = style.clone();
        flick_style.diameter = 160.;
        let first = DabBatch { stroke_id: StrokeId(2), stroke_start: true, stroke_end: false,
            style: flick_style, damage: down.bounds(), ..batch(target) };
        submit_ready(&mut r, FramePacket { dabs: &[down], dab_batches: &[first], commit_rasters: false, ..packet(layer.scene(), extent) }).unwrap();
        let mut dabs = Vec::new();
        for w in pts.windows(2) {
            let (x0, y0, p0) = w[0];
            let (x1, y1, p1) = w[1];
            let dist = (x1 - x0).hypot(y1 - y0);
            let n = if dist > 1e-4 { substeps } else { 1 };
            let dt = (1.0 / 240.0) / n as f32;
            for k in 1..=n {
                let t = k as f32 / n as f32;
                let cx = x0 + (x1 - x0) * t;
                let cy = y0 + (y1 - y0) * t;
                let mut d = blue([cx, cy], 80.);
                d.flow = 1.0;
                d.contact[0] = p0 + (p1 - p0) * t;
                d.motion = [(x1 - x0) / n as f32, (y1 - y0) / n as f32];
                d.previous_contact = [dt, p0, 0.0, 0.0];
                dabs.push(d);
            }
        }
        let mut sent = 1u64;
        let step_chunk = (4 * substeps).max(4);
        for (idx, chunk) in dabs.chunks(step_chunk).enumerate() {
            let is_end = sent as usize + chunk.len() == dabs.len() + 1;
            let mut flick_style = style.clone();
            flick_style.diameter = 160.;
            let b = DabBatch {
                stroke_id: StrokeId(2),
                first_dab: 0,
                dab_count: chunk.len() as u32,
                first_stroke_dab: sent,
                stroke_start: false,
                stroke_end: is_end,
                style: flick_style,
                damage: layer_core::Rect { min: layer_core::Point { x: 0.0, y: 0.0 }, max: layer_core::Point { x: 512.0, y: 512.0 } },
                ..batch(target)
            };
            sent += chunk.len() as u64;
            submit_ready(&mut r, FramePacket { dabs: chunk, dab_batches: &[b], commit_rasters: false, ..packet(layer.scene(), extent) }).unwrap();
            let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
            let mut uploads = crate::Uploads::new(&r.device, 4096);
            let wet = r.wet.target_mut(target).unwrap();
            wet.layer.step(&mut encoder, &mut uploads, super::Tick { grow: idx % 4 == 0 }).unwrap();
            uploads.finish(&encoder);
            encoder.submit(&r.queue);
            crate::test_support::complete_device(&r.device);
        }

        let wet = r.wet.target(target).unwrap();
        let u = float_pixels(&r, wet.layer.coarse.u_texture());
        let w = wet.layer.coarse.u_texture().width() as usize;
        let (mut sum_ux, mut sum_uy, mut max_ux) = (0.0f32, 0.0f32, 0.0f32);
        for ty in 0..2u32 {
            for tx in 0..2u32 {
                let Some(cslot) = wet.layer.coarse.tile_slot([tx, ty]) else { continue };
                let ox = (cslot % super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
                let oy = (cslot / super::coarse::COARSE_SLOTS * super::coarse::COARSE_TILE) as usize;
                for ly in 0..16 {
                    for lx in 0..16 {
                        let v = u[(oy + ly) * w + (ox + lx)];
                        sum_ux += v[0];
                        sum_uy += v[1];
                        max_ux = max_ux.max(v[0]);
                    }
                }
            }
        }
        (sum_ux, sum_uy, max_ux)
    };

    let (ux_1, uy_1, max_1) = run_flick(1, true);
    let (ux_7, uy_7, max_7) = run_flick(7, true);
    let (moving_x1, moving_y1, _) = run_flick(1, false);
    let (moving_x7, moving_y7, _) = run_flick(7, false);
    assert!(max_1 > 0.5, "1x flick must drive live coarse flow: max_1={max_1}");
    let rel_max = (max_7 - max_1).abs() / max_1;
    assert!(rel_max < 0.25, "7x dense spacing must not overshoot 1x coarse velocity: max_7={max_7} vs max_1={max_1}");

    let cross = ux_1 * uy_7 - uy_1 * ux_7;
    let dot = ux_1 * ux_7 + uy_1 * uy_7;
    let angle = cross.atan2(dot).to_degrees().abs();
    assert!(ux_1 > 0.0 && ux_7 > 0.0 && uy_1 < 0.0 && uy_7 < 0.0 && angle < 1.0,
        "flick headings differ by {angle} degrees: ({ux_1}, {uy_1}) vs ({ux_7}, {uy_7})");
    for (stopped, moving) in [(ux_1.hypot(uy_1), moving_x1.hypot(moving_y1)),
                              (ux_7.hypot(uy_7), moving_x7.hypot(moving_y7))] {
        assert!(stopped < 0.85 * moving, "stationary tip must brake the wash: {moving} -> {stopped}");
    }
}

#[test]
fn a_moving_tip_must_rest_on_the_paper_to_leave_a_lift_bead_at_any_size() {
    for size in [64., 256., 512.] {
        let mut style = wash();
        style.diameter = size;
        let mut dab = blue([64., 128.], size * 0.5);
        dab.contact[0] = 1.;
        dab.previous_contact = [1. / 240., 1., 0., 0.];
        let (mut rec, _, _) = super::wet::StrokeRecord::open(&dab, &style, super::CellPitch::Fine);
        for _ in 0..20 {
            rec.advance(&dab, &style).unwrap();
            assert_eq!(rec.dwell_factor(), 0., "moving {size} px tip at {}", dab.center.x);
            dab.center.x += 6.;
        }
        rec.advance(&dab, &style).unwrap();
        for _ in 0..13 { rec.advance(&dab, &style).unwrap(); }
        assert_eq!(rec.dwell_factor(), 1., "resting {size} px tip");
    }
}

#[test]
fn bead_dwell_gate_separates_ease_off_from_50ms_hold_and_preserves_split_and_duplicate_up() {
    let extent = [256, 256];
    let style = wash();
    let read_wb = |r: &WgpuRasterizer, target, slot| brush_record(r, target, slot)[0];
    let make_dab = |x: f32, y: f32, p: f32, prev_p: f32, dx: f32| {
        let mut d = blue([x, y], 32.);
        d.flow = 0.54;
        d.contact = [p, 0.0, 0.0, 0.0];
        d.motion = [dx, 0.0];
        d.previous_contact = [1.0 / 240.0, prev_p, 0.0, 0.0];
        d
    };

    let hold_dabs: Vec<_> = (0..16).map(|_| make_dab(114.0, 128.0, 1.0, 1.0, 0.0)).collect();
    let ease_dabs: Vec<_> = {
        let mut v = Vec::new();
        for i in 0..4 {
            v.push(make_dab(96.0 + i as f32 * 6.0, 128.0, 1.0, 1.0, if i == 0 { 0.0 } else { 6.0 }));
        }
        let mut x = 114.0f32;
        let mut prev_p = 1.0f32;
        for &(dx, p) in &[(10.0f32, 0.75f32), (10.0, 0.5), (10.0, 0.25), (10.0, 0.05)] {
            x += dx;
            v.push(make_dab(x, 128.0, p, prev_p, dx));
            prev_p = p;
        }
        v
    };

    let run_seq = |dabs: &[layer_render::Dab], splits: &[usize], empty_up: bool, discard_up: bool, dup_up: bool| {
        let layer = paint_document(extent, "bead dwell");
        let target = target(&layer);
        let mut r = pinned_renderer(Default::default()).unwrap();
        let mut pos = 0usize;
        for (si, &end) in splits.iter().enumerate() {
            r.wet.timeline_mut().stop();
            let chunk = &dabs[pos..end];
            let is_last_data = si + 1 == splits.len();
            let b = DabBatch {
                stroke_id: StrokeId(1),
                stroke_start: pos == 0,
                first_dab: 0,
                dab_count: chunk.len() as u32,
                first_stroke_dab: pos as u64,
                stroke_end: is_last_data && !empty_up,
                style: style.clone(),
                damage: chunk[0].bounds(),
                ..batch(target)
            };
            submit_ready(&mut r, FramePacket { dabs: chunk, dab_batches: &[b], ..packet(layer.scene(), extent) }).unwrap();
            pos = end;
        }
        let pre_up_wb = if empty_up { Some(read_wb(&r, target, 0)) } else { None };
        let pre_up_px = if empty_up { Some(live_pixels(&r, target, [0, 0])) } else { None };
        let pre_up_dwell = if empty_up { r.wet.target(target).unwrap().strokes.get(&StrokeId(1)).map(|s| s.dwell_factor()) } else { None };
        if empty_up {
            let up = DabBatch {
                stroke_id: StrokeId(1),
                stroke_start: false,
                first_dab: 0,
                dab_count: 0,
                first_stroke_dab: dabs.len() as u64,
                stroke_end: true,
                style: style.clone(),
                damage: layer_core::Rect::EMPTY,
                ..batch(target)
            };
            let up_frame = FramePacket { dabs: &[], dab_batches: &[up], ..packet(layer.scene(), extent) };
            if discard_up {
                r.wet.timeline_mut().stop();
                r.test.discard_frame = true;
                submit_ready(&mut r, up_frame).unwrap();
                assert!(!r.test.discard_frame);
            }
            r.wet.timeline_mut().stop();
            submit_ready(&mut r, up_frame).unwrap();
            if dup_up {
                r.wet.timeline_mut().stop();
                submit_ready(&mut r, up_frame).unwrap();
            }
        }
        assert_eq!(r.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: dabs.len() as u64, closed: true }));
        let final_wb = read_wb(&r, target, 0);
        let final_px = live_pixels(&r, target, [0, 0]);
        (pre_up_dwell, pre_up_wb, pre_up_px, final_wb, final_px)
    };

    let (_, _, _, wb_single, px_single) = run_seq(&hold_dabs, &[hold_dabs.len()], false, false, false);
    let (dwell_hold, pre_wb_hold, pre_px_hold, wb_split, px_split) = run_seq(&hold_dabs, &[5, 11, hold_dabs.len()], true, false, true);
    let (_, _, _, wb_retry, px_retry) = run_seq(&hold_dabs, &[5, 11, hold_dabs.len()], true, true, true);
    assert_eq!(dwell_hold, Some(1.0), "50 ms full-pressure hold inside anchor must reach full dwell factor 1.0");
    assert!(pre_wb_hold.unwrap() - wb_split > 50.0, "50 ms hold bead must debit brush water: {} -> {}", pre_wb_hold.unwrap(), wb_split);
    assert_ne!(pre_px_hold.unwrap(), px_split, "50 ms hold bead must deposit visible paint at Up");
    assert_eq!(wb_single.to_bits(), wb_split.to_bits(), "split + empty Up + duplicate Up must debit identically to single submission");
    assert_eq!(wb_single.to_bits(), wb_retry.to_bits(), "discarded Up retry + duplicate Up must debit identically");
    assert_eq!(px_split, px_retry, "discarded Up retry + duplicate Up must match split submission bit-for-bit");
    let hold_worst = px_single.iter().zip(&px_split)
        .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
        .fold(0f32, f32::max);
    assert!(hold_worst < 0.025, "splitting 50 ms hold across frames must preserve bead result: worst={hold_worst}");

    let (dwell_ease, pre_wb_ease, pre_px_ease, wb_ease, px_ease) = run_seq(&ease_dabs, &[4, ease_dabs.len()], true, false, true);
    let (_, _, _, wb_ease_single, px_ease_single) = run_seq(&ease_dabs, &[ease_dabs.len()], false, false, false);
    assert_eq!(dwell_ease, Some(0.0), "ease-off leaving the dwell area with falling pressure must yield zero dwell factor");
    assert_eq!(pre_wb_ease.unwrap().to_bits(), wb_ease.to_bits(), "ease-off must produce zero bead debit");
    assert_eq!(pre_px_ease.unwrap(), px_ease, "ease-off must produce zero bead deposit");
    assert!((wb_ease - wb_ease_single).abs() <= 1e-2, "wb_ease={wb_ease} vs wb_ease_single={wb_ease_single}");
    let ease_worst = px_ease.iter().zip(&px_ease_single)
        .flat_map(|(a, b)| (0..4).map(move |c| (a[c] - b[c]).abs()))
        .fold(0f32, f32::max);
    assert!(ease_worst < 0.03, "splitting ease-off across frames must preserve zero-bead result: worst={ease_worst}");
}

#[test]
fn separate_strokes_on_one_layer_preserve_first_wash_through_dry_regardless_of_second_preset() {
    let extent = [1024, 512];
    let run_pair = |second_preset: DefaultBrushPreset| {
        let layer = paint_document(extent, "two independent washes");
        let target = target(&layer);
        let mut r = pinned_renderer(Default::default()).unwrap();
        let first_style = wash();
        let second_brush = layer_core::default_brush(second_preset);
        let second_style = DabStyle::for_brush(&second_brush, StrokeTool::Brush);
        let left_dabs: Vec<_> = (0..6).map(|i| {
            let mut d = blue([128.0 + i as f32 * 8.0, 256.0], 32.);
            d.flow = 0.54;
            d.contact = [0.85, 0.0, 0.0, 0.0];
            d.motion = if i == 0 { [0.0, 0.0] } else { [8.0, 0.0] };
            d.previous_contact = [1.0 / 240.0, 0.85, 0.0, 0.0];
            d
        }).collect();
        let left_batch = DabBatch {
            stroke_id: StrokeId(1),
            first_dab: 0,
            dab_count: left_dabs.len() as u32,
            first_stroke_dab: 0,
            stroke_end: true,
            style: first_style,
            damage: layer_core::Rect { min: Point { x: 0.0, y: 0.0 }, max: Point { x: 256.0, y: 512.0 } },
            ..batch(target)
        };
        submit_ready(&mut r, FramePacket { dabs: &left_dabs, dab_batches: &[left_batch], commit_rasters: false, ..packet(layer.scene(), extent) }).unwrap();

        let right_dabs: Vec<_> = (0..6).map(|i| {
            let mut d = ink([860.0 + i as f32 * 8.0, 256.0], second_brush.diameter * 0.5, [0.85, 0.15, 0.1, 1.0]);
            d.flow = 0.54;
            d.contact = [0.85, 0.0, 0.0, 0.0];
            d.motion = if i == 0 { [0.0, 0.0] } else { [8.0, 0.0] };
            d.previous_contact = [1.0 / 240.0, 0.85, 0.0, 0.0];
            d
        }).collect();
        let right_batch = DabBatch {
            stroke_id: StrokeId(2),
            first_dab: 0,
            dab_count: right_dabs.len() as u32,
            first_stroke_dab: 0,
            stroke_end: true,
            style: second_style,
            damage: layer_core::Rect { min: Point { x: 768.0, y: 0.0 }, max: Point { x: 1024.0, y: 512.0 } },
            ..batch(target)
        };
        submit_ready(&mut r, FramePacket { dabs: &right_dabs, dab_batches: &[right_batch], commit_rasters: false, ..packet(layer.scene(), extent) }).unwrap();

        let mut snapshots = Vec::new();
        for serial in 0..80u64 {
            let mut enc = crate::submission::CommandEncoder::new(&r.device, &Default::default());
            let mut uploads = crate::Uploads::new(&r.device, 4096);
            r.wet.target_mut(target).unwrap().layer.step(&mut enc, &mut uploads, super::Tick { grow: serial % 4 == 0 }).unwrap();
            uploads.finish(&enc);
            enc.submit(&r.queue).unwrap();
            crate::test_support::complete_device(&r.device);
            if matches!(serial, 0 | 10 | 40 | 79) {
                let mut left_snap = Vec::new();
                for tile in [[0, 0], [0, 1]] {
                    let out = crate::test_support::page_texture(&r, wgpu::TextureFormat::Rgba32Float);
                    let mut benc = crate::submission::CommandEncoder::new(&r.device, &Default::default());
                    let mut bupl = crate::Uploads::new(&r.device, 4096);
                    r.wet.target_mut(target).unwrap().layer.bake(&mut benc, &mut bupl, tile, None, &out.create_view(&Default::default()), false).unwrap();
                    bupl.finish(&benc);
                    benc.submit(&r.queue).unwrap();
                    crate::test_support::complete_device(&r.device);
                    left_snap.push(float_pixels(&r, &out));
                }
                snapshots.push(left_snap);
            }
        }
        let right_out = crate::test_support::page_texture(&r, wgpu::TextureFormat::Rgba32Float);
        let mut benc = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut bupl = crate::Uploads::new(&r.device, 4096);
        r.wet.target_mut(target).unwrap().layer.bake(&mut benc, &mut bupl, [3, 0], None, &right_out.create_view(&Default::default()), false).unwrap();
        bupl.finish(&benc);
        benc.submit(&r.queue).unwrap();
        crate::test_support::complete_device(&r.device);
        (snapshots, float_pixels(&r, &right_out))
    };

    let (left_a, right_a) = run_pair(DefaultBrushPreset::WatercolorGlaze);
    let (left_b, right_b) = run_pair(DefaultBrushPreset::DryBrush);
    assert_eq!(left_a, left_b, "first wash tiles must match bit-for-bit at every tick regardless of second stroke preset");
    assert_ne!(right_a, right_b, "second stroke marks must differ between Glaze and DryBrush");
}

#[test]
fn new_second_wash_paper_clock_matches_whether_b_down_is_before_or_after_a() {
    let extent = [256, 256];
    let style = wash();
    let non_tick = 4_666_666u64;

    let run = |b_first: bool| {
        let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
        let (_, ta) = crate::test_support::add_paint(&mut artwork, "Layer A", extent);
        let (_, tb) = crate::test_support::add_paint(&mut artwork, "Layer B", extent);
        let doc = Document::from_artwork(artwork).unwrap();
        let mut r = pinned_renderer(Default::default()).unwrap();
        let t0 = web_time::Instant::now() + Duration::from_secs(10);
        let t1 = t0 + Duration::from_nanos(16_666_667);

    let prep_b = ink([160., 128.], 4., [0.2, 0.2, 0.2, 1.0]);
        let seed_a = [blue([96., 128.], 24.); 4];
        let mut init_dabs = Vec::with_capacity(5);
        init_dabs.extend_from_slice(&seed_a);
        init_dabs.push(prep_b);
        let init_batches = [
            DabBatch {
                stroke_id: StrokeId(1),
                first_dab: 0,
                dab_count: 4,
                first_stroke_dab: 0,
                stroke_end: false,
                style: style.clone(),
                damage: seed_a[0].bounds(),
                ..batch(ta)
            },
            DabBatch {
                stroke_id: StrokeId(9),
                first_dab: 4,
                dab_count: 1,
                first_stroke_dab: 0,
                stroke_end: true,
                style: dry(),
                damage: prep_b.bounds(),
                ..batch(tb)
            },
        ];
        submit_ready(&mut r, FramePacket { dabs: &init_dabs, dab_batches: &init_batches, ..packet(doc.scene(), extent) }).unwrap();
        assert!(r.wet.target(tb).is_none(), "Layer B starts without any wet wash");
        drain_gpu(&mut r, doc.scene(), extent);

        r.wet.set_display_rate(60);
        r.wet.timeline_mut().stop();
        let anchor_a = blue([104., 128.], 24.);
        let b_anchor = DabBatch {
            stroke_id: StrokeId(1),
            stroke_start: false,
            first_dab: 0,
            dab_count: 1,
            first_stroke_dab: 4,
            stroke_end: false,
            style: style.clone(),
            damage: anchor_a.bounds(),
            ..batch(ta)
        };
        submit_wet_at(&mut r, FramePacket { dabs: &[anchor_a], dab_batches: &[b_anchor], ..packet(doc.scene(), extent) }, t0);
        for _ in 0..16 {
            r.wet.timed_with_steps(2_000_000, Gpu::Elapsed(non_tick), 0);
            r.wet.stepped_tiles(9_000_000, true, 1);
            r.wet.stepped_tiles(5_000_000, false, 1);
        }
        assert_eq!(r.wet.tick_interval(), 1, "1-tile layer A alone fits within 12 ms tick budget");
        submit_wet_at(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(doc.scene(), extent) }, t1);
        let steps_t1 = r.wet.target(ta).unwrap().layer.steps();
        let t2 = t0 + Duration::from_nanos(33_333_334);

        let mut a1 = blue([120., 128.], 24.);
        a1.motion = [16., 0.];
        let mut b0 = ink([160., 128.], 24., [0.9, 0.1, 0.1, 1.]);
        b0.motion = [-12., 0.];
        let ba = |i| DabBatch {
            stroke_id: StrokeId(1),
            stroke_start: false,
            first_dab: i,
            dab_count: 1,
            first_stroke_dab: 5,
            stroke_end: true,
            style: style.clone(),
            damage: a1.bounds(),
            ..batch(ta)
        };
        let bb = |i| DabBatch {
            stroke_id: StrokeId(10),
            stroke_start: true,
            first_dab: i,
            dab_count: 1,
            first_stroke_dab: 0,
            stroke_end: true,
            style: style.clone(),
            damage: b0.bounds(),
            ..batch(tb)
        };
        let (dabs, batches) = if b_first {
            ([b0, a1], [bb(0), ba(1)])
        } else {
            ([a1, b0], [ba(0), bb(1)])
        };
        submit_wet_at(&mut r, FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }, t2);
        let steps_t2 = r.wet.target(ta).unwrap().layer.steps() - steps_t1;
        let interval = r.wet.tick_interval();
        let mom_a = r.wet.target(ta).unwrap().state.momentum;
        let mom_b = r.wet.target(tb).unwrap().state.momentum;
        let u_a = float_pixels(&r, r.wet.target(ta).unwrap().layer.coarse.u_texture());
        let px_a = live_pixels(&r, ta, [0, 0]);
        (steps_t2, interval, mom_a, mom_b, u_a, px_a)
    };

    let b_before = run(true);
    let b_after = run(false);
    assert_eq!(b_before.0, 0, "new second wash B pushes total step cost to 18 ms so interval becomes 2 and t1 skips stepping");
    assert_eq!(b_before.1, 2, "tick interval reflects combined A + new B tiles");
    assert_eq!(b_before, b_after, "new second wash B before A must produce identical paper clock, momentum, velocity, and pixels as B after A");
}

#[test]
fn a_wide_rigger_matches_a_full_bake_across_the_seam_before_the_first_tick() {
    use layer_core::{DefaultBrushPreset, StrokeTool};

    let extent = [1024, 512];
    let mut r = pinned_renderer(Default::default()).unwrap();
    let doc = paint_document(extent, "rigger seam");
    let target = target(&doc);
    let mut brush = layer_core::default_brush(DefaultBrushPreset::Rigger);
    brush.diameter = 512.0;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let mut dab = blue([728.0, 128.0], 256.0);
    dab.flow = 0.54;
    dab.contact = [1.0, 0.0, 0.0, 0.0];
    dab.previous_contact = [1.0 / 240.0, 1.0, std::f32::consts::PI, 1.0];
    let dabs = [dab; 12];
    let batches = [DabBatch {
        stroke_id: StrokeId(1),
        stroke_start: true,
        first_dab: 0,
        dab_count: dabs.len() as u32,
        first_stroke_dab: 0,
        stroke_end: false,
        style,
        damage: dab.bounds(),
        ..batch(target)
    }];
    submit_ready(&mut r, FramePacket { dabs: &[], dab_batches: &[], ..packet(doc.scene(), extent) }).unwrap();
    r.wet.timeline_mut().stop();
    submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &batches, ..packet(doc.scene(), extent) }).unwrap();
    assert_eq!(r.wet.target(target).unwrap().layer.steps(), 0, "first frame must be zero-tick");

    let display_srgb = |px: [f32; 4]| -> [i32; 3] {
        let a = px[3].clamp(0.0, 1.0);
        [0, 1, 2].map(|c| {
            let comp = (px[c] + (1.0 - a)).clamp(0.0, 1.0);
            (layer_core::color::srgb_encode(comp) * 255.0).round() as i32
        })
    };
    for tile in [[0, 0], [1, 0], [2, 0]] {
        let displayed = live_pixels(&r, target, tile);
        let forced_tex = crate::test_support::page_texture(&r, wgpu::TextureFormat::Rgba32Float);
        let forced_view = forced_tex.create_view(&Default::default());
        crate::test_support::submit_encoded(&mut r, |r, enc| {
            r.wet.target_mut(target).unwrap().layer.bake(enc, &mut r.uploads, tile, None, &forced_view, false).unwrap();
        });
        let forced = float_pixels(&r, &forced_tex);
        if tile == [0, 0] {
            assert_eq!(displayed, forced, "first zero-tick display on tile {tile:?} must match forced bake bit-for-bit");
        } else {
            let worst = displayed.iter().zip(&forced).flat_map(|(&d, &f)| {
                let (ds, fs) = (display_srgb(d), display_srgb(f));
                (0..3).map(move |c| (ds[c] - fs[c]).abs())
            }).max().unwrap_or(0);
            assert!(worst <= 1, "first zero-tick display on tile {tile:?} must match forced bake within 1 sRGB level: worst={worst}");
        }
    }
    let tile0 = live_pixels(&r, target, [0, 0]);
    assert!(at(&tile0, [255, 101])[3] > 0.0, "left-leaning 512 px Rigger at x=728 must paint tile 0 at (255, 101)");
}

#[test]
fn small_rounds_keep_a_loaded_mark_over_a_long_stroke() {
    use layer_core::{color::RgbSpace, BrushStabilization, DocumentNames, EffectValue, PortableId, TextureSource};
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenPhase, SampleFlags, ViewTransform, input_queue};
    use crate::test_support::{pen, view, wait_until};

    let extent = [1800, 400];
    for (preset, diameter) in [
        (DefaultBrushPreset::WatercolorWash, 6.),
        (DefaultBrushPreset::WatercolorWash, 8.),
        (DefaultBrushPreset::WatercolorWash, 12.),
        (DefaultBrushPreset::WatercolorWash, 20.),
        (DefaultBrushPreset::WatercolorDetail, 8.),
        (DefaultBrushPreset::WatercolorDetail, 20.),
    ] {
        let mut doc = Document::new(PortableId::random(), extent[0], extent[1], DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut paper = doc.paper(None).texture;
        if let TextureSource::Program(instance) = &mut paper {
            let seed = instance.program.parameters.iter().position(|p| p.key.as_ref() == "seed").unwrap();
            instance.values[seed] = EffectValue::Number(7.);
        }
        doc.set_paper_texture(Some(paper));
        let renderer = pinned_renderer(doc.composition().color).unwrap();
        let (mut input, consumer) = input_queue(1024);
        let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        let mut brush = layer_core::default_brush(preset);
        brush.diameter = diameter;
        brush.color_rgba_linear = [0., 0., 0., 1.];
        brush.stabilization = BrushStabilization { strength: 0., pressure_smoothing: 0., ..brush.stabilization };
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
        let draw = |engine: &mut CanvasEngine<WgpuRasterizer>, time| {
            wait_until("long small stroke input settles", || {
                engine.render_frame_for(time, time + 16_666_667).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
            });
        };
        draw(&mut engine, 1_000_000_000);
        for i in 0..=252u64 {
            let phase = if i == 0 { PenPhase::Down } else if i == 252 { PenPhase::Up } else { PenPhase::Move };
            let mut event = pen(i + 1, phase, [150. + i as f32 * (715. / 120.), 200.], SampleFlags::PRIMARY);
            event.timestamp_ns = 1_250_000_000 + i * 1_000_000_000 / 120;
            event.pressure = 0.6;
            event.tilt_radians = [0., -20f32.to_radians()];
            input.push(event).unwrap();
            if i % 2 == 0 { draw(&mut engine, event.timestamp_ns); }
        }
        let pixels = engine.backend_mut().readback_srgb_rgba8().unwrap();
        let density = |x: usize| -> (f64, bool) {
            let mut sum = 0.;
            let mut covered = false;
            for y in 176..224 {
                let px = &pixels[(y * extent[0] as usize + x) * 4..][..4];
                let linear = |v: u8| RgbSpace::Srgb.decode(f64::from(v) / 255.);
                let luma = 0.2126 * linear(px[0]) + 0.7152 * linear(px[1]) + 0.0722 * linear(px[2]);
                covered |= luma < 0.95;
                sum -= luma.clamp(1e-6, 1.).ln();
            }
            (sum, covered)
        };
        let start = (200..400).map(|x| density(x).0).sum::<f64>() / 200.;
        let end = (1400..1600).map(|x| density(x).0).sum::<f64>() / 200.;
        let covered = (1400..1600).filter(|&x| density(x).1).count();
        assert!(start >= 2. && end >= 0.6 * start && covered >= 190,
            "{preset:?} {diameter}px: start OD={start}, end OD={end}, covered end columns={covered}/200");
    }
}

type HistoryFields = BTreeMap<(bool, [u32; 2]), Vec<Vec<u8>>>;

fn history_fields(r: &WgpuRasterizer, target: SourceTarget) -> HistoryFields {
    let layer = &r.wet.target(target).expect("the native checkpoint restores a wet wash").layer;
    let fields = layer.fields();
    let textures = [fields[0], fields[1], fields[2], fields[3], layer.dry_cov_texture(), &layer.atlas.hold.texture];
    let mut result = HistoryFields::new();
    let mut collect = |texture: &wgpu::Texture, coarse, side: u32, tiles: Vec<([u32; 2], [u32; 2])>| {
        let bytes = crate::layer_tests::page_bytes(r, texture);
        let pixel_bytes = texture.format().block_copy_size(None).unwrap() as usize;
        let width = texture.width() as usize;
        let side = side as usize;
        for (tile, origin) in tiles {
            let [x, y] = origin.map(|v| v as usize);
            result.entry((coarse, tile)).or_default().push((y..y + side).flat_map(|row| {
                let offset = (row * width + x) * pixel_bytes;
                bytes[offset..offset + side * pixel_bytes].iter().copied()
            }).collect());
        }
    };
    for texture in textures {
        collect(texture, false, layer.pitch().slot_cells(), layer.tiles().map(|tile| (tile, super::slot_origin(layer.slot(tile).unwrap(), layer.pitch()))).collect());
    }
    use super::coarse::{COARSE_SLOTS, COARSE_TILE};
    collect(layer.coarse.u_texture(), true, COARSE_TILE, layer.coarse.slot_order().into_iter().map(|tile| {
        let slot = layer.coarse.tile_slot(tile).unwrap();
        (tile, [slot % COARSE_SLOTS * COARSE_TILE, slot / COARSE_SLOTS * COARSE_TILE])
    }).collect());
    result
}

#[test]
fn native_wet_history_rewinds_two_captured_stroke_boundaries_and_refuses_optionally() {
    use layer_core::{Edit, Editor};
    let extent = EXTENT;
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut doc = paint_document(extent, "wet history");
    let a = target(&doc);
    let (_, b) = crate::layer_tests::placement::append_paint(&mut doc, "independent wash", layer_core::authored::PaintSource {
        domain: extent, raster: Default::default(), base: None, operations: Default::default(),
    });
    let mut editor = Editor::new(doc);
    let mark = |r: &mut WgpuRasterizer, doc: &Document, target, id, contact| {
        let batch = DabBatch { target, ..stroke_of(doc, wash(), id, &contact) };
        held_mark(r, doc, extent, contact, batch, true);
    };
    let refresh = |r: &mut WgpuRasterizer, editor: &mut Editor, ending: bool| {
        let root = RasterRevision::pending();
        let prior = editor.document().target_raster(a).unwrap().identity();
        editor.refresh_raster(a, prior, root.clone()).unwrap();
        if ending { r.end_wash(a, root.identity()); }
        r.wet.timeline_mut().stop();
        idle(r, editor.document());
        root.wait_data().unwrap().tiles.values().for_each(|tile| { tile.wait_backing().unwrap(); });
        editor.settle_refreshes().unwrap();
        root
    };
    mark(&mut r, editor.document(), b, 1, blue([400., 400.], 38.));
    let before_first = RasterRevision::pending();
    editor.refresh_raster(a, editor.document().target_raster(a).unwrap().identity(), before_first.clone()).unwrap();
    mark(&mut r, editor.document(), a, 2, blue([220., 180.], 60.));
    before_first.wait_data().unwrap().tiles.values().for_each(|tile| { tile.wait_backing().unwrap(); });
    editor.settle_refreshes().unwrap();
    let first_fields = history_fields(&r, a);
    let first_pixels = wet_pixels(&r, a);
    assert!(first_pixels.values().flatten().any(|pixel| pixel[3] > 0.5));
    let root = RasterRevision::pending();
    editor.perform(Edit::SetRaster { target: a, revision: root.clone() }).unwrap();
    r.wet.timeline_mut().stop();
    mark(&mut r, editor.document(), a, 3, ink([280., 180.], 50., [0.8, 0.1, 0.2, 1.]));
    root.wait_data().unwrap().tiles.values().for_each(|tile| { tile.wait_backing().unwrap(); });
    let before_second = refresh(&mut r, &mut editor, false);
    let second_fields = history_fields(&r, a);
    let second_pixels = wet_pixels(&r, a);
    assert!(first_fields != second_fields, "the later stroke changes the saved water and pigment");
    let next_tick = |r: &mut WgpuRasterizer, doc: &Document| {
        for _ in 0..16 { r.wet.timed(0, Gpu::Elapsed(0)); }
        r.wet.set_display_rate(60);
        r.wet.timeline_mut().stop();
        r.wet.timeline_mut().start(0);
        let steps = r.wet.target(a).unwrap().layer.steps();
        idle(r, doc);
        assert_eq!(r.wet.target(a).unwrap().layer.steps(), steps + 1, "the wash advances exactly one actual paper tick");
        history_fields(r, a)
    };
    let next_fields = next_tick(&mut r, editor.document());

    let root = RasterRevision::pending();
    editor.perform(Edit::SetRaster { target: a, revision: root.clone() }).unwrap();
    mark(&mut r, editor.document(), a, 4, ink([220., 270.], 45., [0.1, 0.7, 0.2, 1.]));
    root.wait_data().unwrap().tiles.values().for_each(|tile| { tile.wait_backing().unwrap(); });
    let outgoing = refresh(&mut r, &mut editor, true);
    let outgoing_fields = history_fields(&r, a);
    let outgoing_pixels = wet_pixels(&r, a);
    assert!(outgoing_fields != second_fields);

    let independent = history_fields(&r, b);
    let independent_session = r.wet.target(b).unwrap().session;
    let restore = |r: &mut WgpuRasterizer, doc: &Document, expected: &RasterRevision, stroke: StrokeId,
        fields: &HistoryFields, pixels: &BTreeMap<[u32; 2], Vec<[f32; 4]>>, discard: bool| {
        assert_eq!(doc.target_raster(a), Some(expected));
        let restore = [(a, expected.clone())];
        let frame = FramePacket { restore_rasters: &restore, ..packet(doc.scene(), extent) };
        r.wet.timeline_mut().stop();
        if discard {
            let before = history_fields(r, a);
            r.test.discard_frame = true;
            submit_ready(r, frame).unwrap();
            assert!(!r.test.discard_frame, "the restore encoder was discarded");
            assert!(r.wet_status().restores.unwrap().is_empty(), "abandonment emits no restore receipt");
            assert!(before == history_fields(r, a), "abandonment keeps the old wet fields");
        }
        r.wet.timeline_mut().stop();
        submit_ready(r, frame).unwrap();
        let status = r.wet_status();
        let receipts = status.restores.unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!((receipts[0].target, receipts[0].revision), (a, expected.identity()));
        assert_eq!(receipts[0].wash.as_ref().unwrap().as_ref().map(|(stroke, _)| *stroke), Some(stroke), "the native root restores its own wash");
        assert!(history_fields(r, a) == *fields, "fine and coarse fields rewind to the exact captured stroke boundary");
        for (&tile, original) in pixels {
            let error = difference(&stored_pixels(r, a, tile), original);
            assert!(error <= STORED, "the native raster matches its captured projection: stroke {stroke:?}, tile {tile:?}, error={error}");
        }
        assert_eq!(r.wet.target(b).unwrap().session, independent_session);
        assert!(history_fields(r, b) == independent, "the independent wash does not rewind");
    };

    assert_eq!(editor.undo_len(), 2);
    assert!(editor.undo().unwrap());
    restore(&mut r, editor.document(), &before_second, StrokeId(3), &second_fields, &second_pixels, false);
    assert!(editor.undo().unwrap());
    restore(&mut r, editor.document(), &before_first, StrokeId(2), &first_fields, &first_pixels, true);
    assert!(editor.redo().unwrap());
    restore(&mut r, editor.document(), &before_second, StrokeId(3), &second_fields, &second_pixels, false);
    assert!(editor.redo().unwrap());
    restore(&mut r, editor.document(), &outgoing, StrokeId(4), &outgoing_fields, &outgoing_pixels, false);

    assert!(editor.undo().unwrap());
    restore(&mut r, editor.document(), &before_second, StrokeId(3), &second_fields, &second_pixels, false);
    assert!(next_tick(&mut r, editor.document()) == next_fields, "the resumed paper tick matches the original wash at the captured phase");

    assert!(editor.undo().unwrap());
    let grant = r.raster_tiers.paint.grant();
    r.raster_tiers.paint.set_grant(0);
    r.wet.timeline_mut().stop();
    submit_ready(&mut r, FramePacket { restore_rasters: &[(a, before_first.clone())], ..packet(editor.document().scene(), extent) }).unwrap();
    r.raster_tiers.paint.set_grant(grant);
    let receipts = r.wet_status().restores.unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!((receipts[0].target, receipts[0].revision), (a, before_first.identity()));
    assert!(receipts[0].wash == Ok(None) && r.wet.target(a).is_none(), "no optional room still restores the exact dry native root");
    for (&tile, original) in &first_pixels {
        assert!(difference(&stored_pixels(&mut r, a, tile), original) <= STORED);
    }
    assert_eq!(r.wet.target(b).unwrap().session, independent_session);
}

#[test]
fn native_pen_down_captures_the_flow_before_the_next_contact_and_undo_restores_it() {
    use crate::test_support::{pen, view, wait_until};
    use layer_core::BrushStabilization;
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenPhase, SampleFlags, ViewTransform, input_queue};

    let doc = paint_document(EXTENT, "pen history");
    let target = target(&doc);
    let owner = crate::layer_tests::placement::occurrence_id(&doc);
    let renderer = pinned_renderer(doc.composition().color).unwrap();
    let (mut input, consumer) = input_queue(128);
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view(EXTENT), ViewTransform::IDENTITY).unwrap();
    engine.set_active_layer(owner).unwrap();
    engine.hold_wet_refreshes(true);
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 100.;
    brush.stabilization = BrushStabilization { strength: 0., pressure_smoothing: 0., ..brush.stabilization };
    engine.set_brush(brush).unwrap();

    let draw = |engine: &mut CanvasEngine<WgpuRasterizer>, time| {
        wait_until("the queued pen samples reach the renderer", || {
            engine.render_frame_for(time, time + 16_666_667).unwrap();
            engine.backend_mut().wait_idle().unwrap();
            if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
        });
    };
    draw(&mut engine, 1_000_000_000);
    for i in 0..=8u64 {
        let phase = if i == 0 { PenPhase::Down } else if i == 8 { PenPhase::Up } else { PenPhase::Move };
        let mut event = pen(i + 1, phase, [100. + i as f32 * 9., 200.], SampleFlags::PRIMARY);
        event.timestamp_ns = 1_250_000_000 + i * 8_333_333;
        input.push(event).unwrap();
        draw(&mut engine, event.timestamp_ns);
    }
    let lifted = engine.document().target_raster(target).unwrap().clone();
    wait_until("the first native stroke is backed", || {
        engine.render_frame_for(1_400_000_000, 1_416_666_667).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        lifted.host_backed().then_some(()).ok_or(())
    });
    std::thread::sleep(Duration::from_millis(40));
    draw(&mut engine, 1_500_000_000);

    let consumed = engine.metrics().input_events;
    let mut down = pen(10, PenPhase::Down, [300., 200.], SampleFlags::PRIMARY);
    down.timestamp_ns = 1_600_000_000;
    input.push(down).unwrap();
    let before = wait_until("the pre-Down root is submitted before the queued contact", || {
        engine.render_frame_for(down.timestamp_ns, down.timestamp_ns + 16_666_667).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        assert_eq!(engine.metrics().input_events, consumed, "the next Down is not consumed while its separate wet capture is pending");
        let root = engine.document().target_raster(target).unwrap().clone();
        if root != lifted && engine.backend().wet.flushed(target, &root) { Ok(root) } else { Err(()) }
    });
    assert!(engine.backend_mut().wet_status().wet.iter().any(|wash| wash.target == target && wash.current_capture == Some(before.identity())));
    let fields = history_fields(engine.backend(), target);
    let captured = wet_pixels(engine.backend(), target);
    draw(&mut engine, down.timestamp_ns + 16_666_667);
    for i in 0..=6u64 {
        let phase = if i == 6 { PenPhase::Up } else { PenPhase::Move };
        let mut event = pen(11 + i, phase, [300. + i as f32 * 12., 200.], SampleFlags::PRIMARY);
        event.timestamp_ns = 1_625_000_000 + i * 8_333_333;
        input.push(event).unwrap();
        draw(&mut engine, event.timestamp_ns);
    }
    assert_ne!(engine.document().target_raster(target).unwrap(), &before);
    assert!(history_fields(engine.backend(), target) != fields, "the second real contact changes the wet simulation");

    engine.hold_wet_refreshes(false);
    engine.backend_mut().wet.timeline_mut().age(20 * 360);
    wait_until("the second wash dries and its atlas is released", || {
        engine.render_frame_for(1_780_000_000, 1_796_666_667).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        (engine.backend().wet.target(target).is_none() && !engine.wet_refresh_pending()).then_some(()).ok_or(())
    });
    let dry = engine.document().target_raster(target).unwrap().clone();
    assert!(dry.host_backed());

    wait_until("Undo restores the stroke boundary after drying", || {
        match engine.undo() {
            Ok(true) => Ok(()),
            Ok(false) => panic!("the second stroke did not enter history"),
            Err(layer_core::DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")) => {
                engine.render_frame_for(1_800_000_000, 1_816_666_667).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                Err(())
            }
            Err(error) => panic!("undo failed: {error}"),
        }
    });
    assert_eq!(engine.document().target_raster(target), Some(&before));
    wait_until("the renderer restores the captured native wash", || {
        engine.backend_mut().wet.timeline_mut().stop();
        engine.render_frame_for(1_900_000_000, 1_916_666_667).unwrap();
        engine.backend_mut().wait_idle().unwrap();
        if engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
    });
    assert!(history_fields(engine.backend(), target) == fields, "Undo restores the exact pre-Down fields");
    for (&tile, original) in &captured {
        let error = difference(&stored_pixels(engine.backend_mut(), target, tile), original);
        assert!(error <= STORED, "Undo raster tile {tile:?}: {error}");
    }
}

#[test]
fn native_wet_history_restore_with_a_first_dab_matches_a_separate_restore_and_dab() {
    let extent = [1024, 512];
    let mut r = pinned_renderer(Default::default()).unwrap();
    let mut doc = paint_document(extent, "restore plus contact");
    let target = target(&doc);
    let seed = blue([90., 100.], 32.);
    let seed_batch = stroke_of(&doc, wash(), 1, &seed);
    held_mark(&mut r, &doc, extent, seed, seed_batch, true);
    let prior = RasterRevision::pending();
    paint_mut(&mut doc).raster = prior.clone();
    r.wet.timeline_mut().stop();
    idle(&mut r, &doc);
    backed(&doc);
    let prior_tiles = r.wet.target(target).unwrap().layer.tiles().collect::<Vec<_>>();
    assert!(!prior_tiles.contains(&[2, 0]), "the checkpoint does not already hold the new contact's tile");

    let later = blue([155., 100.], 40.);
    draw(&mut r, &mut doc, wash(), 2, later, false);
    let contact = ink([520., 100.], 30., [0.8, 0.1, 0.2, 1.]);
    let new_stroke = stroke_of(&doc, wash(), 3, &contact);
    let restored = [(target, prior.clone())];

    r.wet.timeline_mut().stop();
    submit_ready(&mut r, FramePacket { restore_rasters: &restored, ..packet(doc.scene(), extent) }).unwrap();
    let receipts = r.wet_status().restores.unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!(receipts[0].wash.as_ref().unwrap().as_ref().map(|(stroke, _)| *stroke), Some(StrokeId(1)));
    let steps = r.wet.target(target).unwrap().layer.steps();
    paint_mut(&mut doc).raster = RasterRevision::pending();
    r.wet.timeline_mut().stop();
    submit_pending(&mut r, FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&new_stroke), ..packet(doc.scene(), extent) });
    assert_eq!(r.wet.target(target).unwrap().layer.steps(), steps);
    backed(&doc);
    let separate = history_fields(&r, target);
    let pixels = stored_pixels(&mut r, target, [2, 0]);
    assert!(at(&pixels, [520, 100])[3] > 0.);

    let combined = RasterRevision::pending();
    paint_mut(&mut doc).raster = combined.clone();
    r.wet.timeline_mut().stop();
    submit_pending(&mut r, FramePacket { dabs: &[contact], dab_batches: &[new_stroke], restore_rasters: &restored, ..packet(doc.scene(), extent) });
    assert_eq!(r.wet.target(target).unwrap().layer.steps(), steps);
    let receipts = r.wet_status().restores.unwrap();
    assert_eq!(receipts.len(), 1);
    assert_eq!((receipts[0].target, receipts[0].revision), (target, prior.identity()));
    assert_eq!(receipts[0].wash.as_ref().unwrap().as_ref().map(|(stroke, _)| *stroke), Some(StrokeId(3)));
    assert!(history_fields(&r, target) == separate, "combined restore plus first dab matches separate submissions");
    assert!(difference(&stored_pixels(&mut r, target, [2, 0]), &pixels) <= STORED);
    backed(&doc);
    assert!(combined.host_backed(), "the combined contact publishes the new native root");
}

#[test]
fn leaned_chisels_keep_authored_twist_and_turn_continuously() {
    use layer_core::{DefaultBrushPreset as P, StrokeTool};
    let angular_distance = |a: [f32; 2], b: [f32; 2]| {
        (a[0] * b[1] - a[1] * b[0]).abs().atan2((a[0] * b[0] + a[1] * b[1]).abs())
    };
    for preset in [P::FlatWash, P::Filbert] {
        let brush = layer_core::default_brush(preset);
        let style = layer_render::DabStyle::for_brush(&brush, StrokeTool::Brush);
        let pose = |angle: f32, azimuth: f32, lean: f32| {
            let mut pen = crate::tests::test_dab([128.; 2], [0.2, 0.2, 0.2, 1.], brush.flow);
            pen.rotation = [angle.cos(), angle.sin()];
            pen.contact[0] = 1.;
            pen.previous_contact = [1. / 240., 1., azimuth, lean / 1.2];
            let (mut stroke, _, _) = super::wet::StrokeRecord::open(&pen, &style, super::CellPitch::Fine);
            stroke.advance(&pen, &style).unwrap().0.chisel
        };
        let default_angle = brush.angle_radians;
        let azimuth = 0.6;
        let across = azimuth + std::f32::consts::FRAC_PI_2;
        let twist = 30f32.to_radians();
        let default = pose(default_angle, azimuth, 30f32.to_radians());
        assert!(angular_distance(default, [across.cos(), across.sin()]) < 0.01);
        let edited = pose(default_angle + twist, azimuth, 30f32.to_radians());
        assert!(angular_distance(edited, [(across + twist).cos(), (across + twist).sin()]) < 0.01,
            "{preset:?}: authored 30-degree twist was discarded: {edited:?}");
        let mut follow = style.clone();
        follow.follow_direction = 1.;
        let mut dab = crate::tests::test_dab([128.; 2], [0., 0., 0., 1.], brush.flow);
        dab.rotation = [twist.cos(), twist.sin()];
        dab.contact[0] = 1.;
        dab.previous_contact = [1. / 240., 1., azimuth, 0.6];
        let (mut record, _, _) = super::wet::StrokeRecord::open(&dab, &follow, super::CellPitch::Fine);
        assert!(angular_distance(record.advance(&dab, &follow).unwrap().0.chisel, dab.rotation) < 0.001);
        for azimuth in [-0.0001f32, 0.0001] {
            let mut previous = pose(default_angle + twist, azimuth, 0.);
            for inclination in 1..=30 {
                let next = pose(default_angle + twist, azimuth, (inclination as f32).to_radians());
                assert!(angular_distance(previous, next) < 8f32.to_radians(),
                    "{preset:?} azimuth {azimuth} inclination {inclination}: {previous:?} -> {next:?}");
                previous = next;
            }
        }
    }
}

fn backlogged_512_pixel_wash() -> (WgpuRasterizer, Document, RasterRevision) {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let extent = [1792, 768];
    let mut layer = paint_document(extent, "backlogged wash");
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 512.;
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let contacts: Vec<_> = (0..900).map(|i| {
        let mut dab = blue([48. + 1.85 * i as f32, 384.], 256.);
        dab.motion = [if i == 0 { 0. } else { 1.85 }, 0.];
        dab.contact[0] = if i % 2 == 0 { 1. } else { 0.97 };
        dab
    }).collect();
    let batch = DabBatch {
        dab_count: contacts.len() as u32,
        damage: contacts.iter().fold(layer_core::Rect::EMPTY, |rect, dab| rect.union(dab.bounds())),
        stroke_end: true,
        ..stroke_of(&layer, style, 1, &contacts[0])
    };
    let root = RasterRevision::pending();
    paint_mut(&mut layer).raster = root.clone();
    let frame = FramePacket { dabs: &contacts, dab_batches: &[batch], ..packet(layer.scene(), extent) };
    r.set_ink(layer_render::InkFrame { mark: BACKLOGGED_INK, canvas_update: true, final_stroke: Some(StrokeId(1)) });
    submit_ready(&mut r, frame).unwrap();
    assert!(r.wash_work.is_some() && !r.can_capture_raster() && root.try_data().is_none());
    (r, layer, root)
}

const BACKLOGGED_INK: Option<layer_render::InkMark> = Some(layer_render::InkMark { stroke: StrokeId(1), through_ns: 9_000_000 });

#[test]
fn a_backlogged_wash_marks_its_ink_on_the_settlement_that_draws_it() {
    let (mut r, layer, _) = backlogged_512_pixel_wash();
    let view = packet(layer.scene(), layer.composition().size).view;
    let deadline = Instant::now() + DEADLINE;
    while r.has_pending_submission() {
        assert_eq!(r.take_composed_ink(), Default::default(), "the wash is not drawn while it drains");
        assert!(Instant::now() < deadline, "wash did not publish");
        crate::test_support::complete(&r);
        r.poll_pending(view).unwrap();
    }
    assert_eq!(r.take_composed_ink(), layer_render::InkFrame { mark: BACKLOGGED_INK, canvas_update: true, final_stroke: Some(StrokeId(1)) });
}

fn ink_at(through_ns: u64, canvas_update: bool, final_stroke: Option<StrokeId>) -> layer_render::InkFrame {
    layer_render::InkFrame { mark: Some(layer_render::InkMark { stroke: StrokeId(1), through_ns }), canvas_update, final_stroke }
}

fn shown_stroke() -> (WgpuRasterizer, Document) {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "shown stroke");
    let contact = blue([128., 128.], 24.);
    r.set_ink(ink_at(100, true, None));
    crate::test_support::submit_settled(&mut r, FramePacket { dabs: &[contact], dab_batches: &[stroke_of(&layer, dry(), 1, &contact)], ..packet(layer.scene(), EXTENT) });
    assert_eq!(r.take_composed_ink(), ink_at(100, true, None));
    (r, layer)
}

#[test]
fn a_frame_that_composites_nothing_claims_no_ink() {
    let (mut r, layer) = shown_stroke();
    let contact = blue([200., 128.], 24.);
    let end = DabBatch { dab_count: 0, stroke_start: false, damage: layer_core::Rect::EMPTY, ..stroke_of(&layer, dry(), 1, &contact) };
    r.set_ink(ink_at(200, true, None));
    submit_ready(&mut r, FramePacket { dab_batches: &[end], composite_all: false, ..packet(layer.scene(), EXTENT) }).unwrap();
    assert_eq!(r.take_composed_ink(), ink_at(100, false, None), "the shown image still ends at the earlier paint");
    r.set_ink(ink_at(300, false, None));
    let stroke = DabBatch { stroke_start: false, ..stroke_of(&layer, dry(), 1, &contact) };
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[stroke], composite_all: false, ..packet(layer.scene(), EXTENT) }).unwrap();
    assert_eq!(r.take_composed_ink(), ink_at(300, true, None), "the waiting paint publishes with the image that shows it");
}

#[test]
fn a_settlement_after_the_paint_is_shown_keeps_the_shown_image() {
    let (mut r, layer) = shown_stroke();
    r.set_ink(ink_at(100, false, Some(StrokeId(1))));
    idle(&mut r, &layer);
    assert_eq!(r.take_composed_ink(), ink_at(100, false, None), "an unchanged image carries no new paint");
    assert_eq!(r.take_settled_final(), Some(StrokeId(1)));
}

#[test]
fn a_held_step_publishes_its_paint_on_the_composite_that_shows_it() {
    use crate::frame_pace::FinishKind;
    for inline in [true, false] {
        let (mut r, layer) = shown_stroke();
        for kind in [FinishKind::StampMerge, FinishKind::NativeCapture] { r.frame_pace.pin_finish_cost(kind, if inline { 0.001 } else { 1000. }); }
        let contact = blue([200., 128.], 24.);
        r.set_ink(ink_at(200, true, None));
        held_mark(&mut r, &layer, EXTENT, contact, DabBatch { stroke_start: false, ..stroke_of(&layer, dry(), 1, &contact) }, false);
        assert_eq!(r.take_composed_ink(), ink_at(100, false, None), "a step that is not composited shows nothing yet");
        r.set_ink(ink_at(200, false, Some(StrokeId(1))));
        held_mark(&mut r, &layer, EXTENT, contact, DabBatch { stroke_start: false, ..stroke_of(&layer, dry(), 1, &contact) }, true);
        assert_eq!(r.take_composed_ink(), ink_at(200, true, inline.then_some(StrokeId(1))));
        crate::test_support::finish_pending(&mut r, packet(layer.scene(), EXTENT).view).unwrap();
        assert_eq!(r.take_settled_final(), (!inline).then_some(StrokeId(1)), "a stroke that finishes in steps settles after its last one");
    }
}

#[test]
fn a_backlogged_512_pixel_wash_paces_issued_work_and_publishes_its_last_page() {
    use crate::submission::{wash_observer, CommandEncoder};
    wash_observer::start();
    let (mut r, layer, root) = backlogged_512_pixel_wash();
    let target = target(&layer);
    let view = packet(layer.scene(), layer.composition().size).view;
    assert!(r.wet_status().wet.is_empty());
    r.end_wash(target, root.identity());
    assert_ne!(r.wet.target(target).unwrap().ending, Some(root.identity()));
    let deadline = Instant::now() + DEADLINE;
    while r.has_pending_submission() {
        assert!(Instant::now() < deadline, "wash did not publish");
        crate::test_support::complete(&r);
        r.poll_pending(view).unwrap();
    }
    crate::test_support::complete(&r);
    let work = wash_observer::finish();
    assert!(work.len() > 1 && work.iter().map(|chunk| chunk[1]).sum::<u64>() > u64::from(CommandEncoder::WASH_VISITS), "{work:?}");
    for [groups, visits, pages, dispatches, _] in work {
        assert!(groups <= u64::from(CommandEncoder::WASH_GROUPS) && visits <= u64::from(CommandEncoder::WASH_VISITS)
            && pages <= u64::from(CommandEncoder::WASH_PAGES) && dispatches <= u64::from(CommandEncoder::WASH_DISPATCHES),
            "{groups} groups, {visits} visits, {pages} pages, {dispatches} dispatches");
    }
    assert_eq!(r.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: 900, closed: true }));
    assert!(root.try_data().unwrap().unwrap().tiles.keys().any(|key| key.coordinate == [6, 1]));
    assert!(live_pixels(&r, target, [6, 1]).iter().any(|pixel| pixel[3] > 0.02));
}

fn stock_ink_wash_hatch(floor: bool) -> (WgpuRasterizer, Document, RasterRevision, Vec<layer_render::Dab>, DabBatch) {
    let mut r = pinned_renderer(Default::default()).unwrap();
    for _ in 0..if floor { 11 } else { 0 } { r.wash_budget.observe(u64::MAX / 4, 1., STEP_PERIOD.as_nanos() as u64); }
    let extent = [1024, 1024];
    let mut layer = paint_document(extent, "stock ink wash hatch");
    let brush = layer_core::default_brush(DefaultBrushPreset::InkWash);
    let style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let step = brush.spacing * brush.diameter / std::f32::consts::SQRT_2;
    let contacts: Vec<_> = (0..240).map(|i| {
        let ramp = 1. - (i as f32 / 119.5 - 1.).abs();
        let mut dab = blue([200. + step * i as f32, 160. + step * i as f32], brush.diameter / 2.);
        dab.motion = if i == 0 { [0.; 2] } else { [step; 2] };
        dab.contact = [0.3 + 0.5 * ramp, 0.4, i as f32 * brush.spacing, 0.];
        dab
    }).collect();
    let batch = DabBatch {
        dab_count: contacts.len() as u32,
        damage: contacts.iter().fold(layer_core::Rect::EMPTY, |rect, dab| rect.union(dab.bounds())),
        stroke_end: true,
        ..stroke_of(&layer, style, 1, &contacts[0])
    };
    let root = RasterRevision::pending();
    paint_mut(&mut layer).raster = root.clone();
    (r, layer, root, contacts, batch)
}

#[test]
fn a_stock_ink_wash_drains_bounded_prefixes_one_completion_at_a_time_and_paints_what_the_floor_budget_paints() {
    use crate::submission::{wash_observer, CommandEncoder};
    let bounded = |part: &[[u64; 5]]| {
        let dispatches = part.iter().map(|chunk| chunk[3]).sum::<u64>();
        assert!(dispatches <= u64::from(CommandEncoder::WASH_DISPATCHES), "a wash part held {dispatches} dispatches");
    };
    let drained = |floor: bool| {
        let (mut r, layer, root, contacts, batch) = stock_ink_wash_hatch(floor);
        let target = target(&layer);
        let frame = packet(layer.scene(), layer.composition().size);
        wash_observer::start();
        submit_ready(&mut r, FramePacket { dabs: &contacts, dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
        r.end_wash(target, root.identity());
        let mut parts = vec![wash_observer::submitted()];
        assert!(!parts[0].is_empty() && r.wash_work.is_some(), "the first frame submitted no wash part or staged nothing after it");
        bounded(&parts[0]);
        let ready = std::mem::replace(&mut r.background_ready, Arc::new(std::sync::atomic::AtomicBool::new(false)));
        crate::test_support::complete(&r);
        assert!(ready.load(std::sync::atomic::Ordering::Acquire), "the first part's completion did not open its drain gate");
        for _ in 0..4 { r.poll_pending(frame.view).unwrap(); }
        assert!(wash_observer::submitted().is_empty() && root.try_data().is_none(), "a closed drain gate submitted or captured wash work");
        r.background_ready = ready.clone();
        r.poll_pending(frame.view).unwrap();
        parts.push(wash_observer::submitted());
        let first_calls = parts[0].iter().map(|chunk| chunk[3]).sum::<u64>();
        assert!(parts[1].first().is_some_and(|chunk| chunk[4] == first_calls) && !Arc::ptr_eq(&r.background_ready, &ready),
            "an open drain gate did not submit exactly the next part behind a gate of its own");
        let deadline = Instant::now() + DEADLINE;
        while r.has_pending_submission() {
            assert!(Instant::now() < deadline, "wash did not publish");
            crate::test_support::complete(&r);
            r.poll_pending(frame.view).unwrap();
            parts.push(wash_observer::submitted());
        }
        crate::test_support::complete(&r);
        parts.push(wash_observer::finish());
        parts.retain(|part| !part.is_empty());
        let mut calls = 0;
        for part in &parts {
            bounded(part);
            for chunk in part {
                assert_eq!(chunk[4], calls, "a wash part was submitted out of order");
                calls += chunk[3];
            }
        }
        assert_eq!(r.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: contacts.len() as u64, closed: true }));
        let captured: Vec<_> = root.try_data().unwrap().unwrap().tiles.keys().copied().collect();
        let pixels: Vec<_> = captured.iter().map(|key| live_pixels(&r, target, key.coordinate)).collect();
        assert!(pixels.iter().flatten().any(|pixel| pixel[3] > 0.02), "the wash painted nothing");
        (parts.len(), calls, captured, pixels)
    };
    let (full_parts, full_calls, full_captured, full_pixels) = drained(false);
    let (floor_parts, floor_calls, floor_captured, floor_pixels) = drained(true);
    assert!(full_parts > 1 && floor_parts > full_parts, "parts at the full budget {full_parts}, at the floor {floor_parts}");
    assert_eq!(full_calls, floor_calls, "the floor budget changed the recorded wash");
    assert_eq!(full_captured, floor_captured);
    assert!(full_pixels == floor_pixels, "the floor budget painted different pixels");
}

#[test]
fn a_retired_queue_between_stock_ink_wash_prefixes_stops_its_capture_and_submits_nothing_more() {
    use crate::submission::wash_observer;
    let (mut r, layer, root, contacts, batch) = stock_ink_wash_hatch(false);
    let frame = packet(layer.scene(), layer.composition().size);
    wash_observer::start();
    submit_ready(&mut r, FramePacket { dabs: &contacts, dab_batches: std::slice::from_ref(&batch), ..frame }).unwrap();
    assert!(r.wash_work.is_some() && !wash_observer::submitted().is_empty(), "the stock ink wash did not drain in parts");
    crate::test_support::complete(&r);
    r.device.poll_binding().retire_lost(|| {});
    assert!(r.poll_pending(frame.view).is_err());
    assert!(r.wash_work.is_none() && r.settling.is_none() && r.device_lost);
    assert!(wash_observer::submitted().is_empty(), "a retired queue finished another wash part");
    assert!(matches!(root.failures().as_slice(), [layer_core::raster::RasterFailure::Stopped(_)]));
    assert!(r.wet.watermark(target(&layer)).is_none(), "a retired queue accepted part of the wash");
}

#[test]
fn a_retired_queue_between_wash_submissions_stops_the_pending_capture() {
    let (mut r, layer, root) = backlogged_512_pixel_wash();
    crate::test_support::complete(&r);
    r.device.poll_binding().retire_lost(|| {});
    let view = packet(layer.scene(), layer.composition().size).view;
    assert!(r.poll_pending(view).is_err());
    assert!(r.wash_work.is_none() && r.settling.is_none() && r.device_lost);
    assert!(matches!(root.failures().as_slice(), [layer_core::raster::RasterFailure::Stopped(_)]));
    assert!(r.wet.watermark(target(&layer)).is_none());
}

#[test]
fn ordinary_wash_frames_share_the_budget_until_their_queue_receipts_complete() {
    use crate::submission::CommandEncoder;
    let r = pinned_renderer(Default::default()).unwrap();
    let mut flights = super::WashFlights::default();
    let half = [CommandEncoder::WASH_GROUPS / 2, CommandEncoder::WASH_VISITS / 2, CommandEncoder::WASH_PAGES / 2];
    let mut first = CommandEncoder::new(&r.device, &Default::default());
    let mut second = CommandEncoder::new(&r.device, &Default::default());
    assert!(flights.admits(half));
    flights.issued(first.submission(), half);
    assert!(!flights.full() && flights.admits(half));
    flights.issued(second.submission(), half);
    assert!(flights.full());
    for extra in [[1, 0, 0], [0, 1, 0], [0, 0, 1]] { assert!(!flights.admits(extra)); }
    let done = first.submit(&r.queue).unwrap();
    r.device.poll(wgpu::PollType::Wait { submission_index: Some(done), timeout: Some(DEADLINE) }).unwrap();
    assert!(flights.busy() && !flights.full() && flights.admits(half));
    drop(second);
    assert!(!flights.busy() && flights.admits(half.map(|v| 2 * v)));
}
#[test]
fn a_moving_wash_certifies_the_pixels_rebaked_on_both_sides_of_a_seam() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let doc = paint_document(EXTENT, "wash crossing a page corner");
    let target = target(&doc);
    let pages = [[0, 0], [1, 0], [0, 1], [1, 1]];
    let receipt = |r: &WgpuRasterizer, tile| {
        let version = r.current_raster_version(target, RasterPlane::Color, tile).unwrap();
        r.read_layer_color(target, tile, &version, None).unwrap().input()
    };
    submit_ready(&mut r, packet(doc.scene(), EXTENT)).unwrap();
    r.wet.timeline_mut().stop();
    let mut dab = blue([254., 252.], 31.);
    let mut stroke = DabBatch { stroke_end: false, ..stroke_of(&doc, wash(), 1, &dab) };
    submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[stroke.clone()], ..packet(doc.scene(), EXTENT) }).unwrap();
    let before = pages.map(|tile| (receipt(&r, tile), live_pixels(&r, target, tile)));
    dab.center.x += 9.;
    stroke.stroke_start = false;
    stroke.first_stroke_dab = 1;
    stroke.damage = dab.bounds();
    submit_ready(&mut r, FramePacket { dabs: &[dab], dab_batches: &[stroke], ..packet(doc.scene(), EXTENT) }).unwrap();
    for (tile, (prior, pixels)) in pages.into_iter().zip(before) {
        let region = receipt(&r, tile).changed_since(&prior).expect("the second dab writes in place");
        assert!(region.area() < u64::from(crate::PAGE_SIZE).pow(2) / 4, "{tile:?} reports {region:?}");
        let actual = live_pixels(&r, target, tile);
        let forced = crate::test_support::page_texture(&r, r.device.working_format());
        let view = forced.create_view(&Default::default());
        crate::test_support::submit_encoded(&mut r, |r, encoder| {
            let wet = r.wet.target_mut(target).unwrap();
            let finish = wet.layer.finished.as_ref().unwrap().0;
            wet.layer.bake(encoder, &mut r.uploads, tile, None, &view, finish).unwrap();
        });
        let dense = float_pixels(&r, &forced);
        let mut changed = 0;
        for (i, (&pixel, &old)) in actual.iter().zip(&pixels).enumerate() {
            assert_eq!(pixel.map(f32::to_bits), dense[i].map(f32::to_bits), "dense bake at {tile:?}/{i}");
            if pixel.map(f32::to_bits) != old.map(f32::to_bits) {
                let (x, y) = (i as u32 % crate::PAGE_SIZE, i as u32 / crate::PAGE_SIZE);
                assert!(x >= region.min_x() && x < region.max_x() && y >= region.min_y() && y < region.max_y());
                changed += 1;
            }
        }
        assert!(changed > 0, "the moving dab changes pixels in {tile:?}");
    }
}

#[test]
fn coarse_pitch_selection_strip_rebake_and_tapered_seam() {
    for pitch in [super::CellPitch::Fine, super::CellPitch::Coarse] {
        let mut r = pinned_renderer(Default::default()).unwrap();
        r.wet = super::Wet::new(pitch);
        let mut layer = paint_document(EXTENT, "selection strip");
        set_source(&mut layer, layer_core::color::source::rgba8_source(EXTENT, |x, y| {
            [(x * 7 % 251) as u8, (y * 13 % 241) as u8, ((x + y) * 5 % 239) as u8, 255]
        }));
        idle(&mut r, &layer);
        let target = target(&layer);
        let before = stored_pixels(&mut r, target, [0, 0]);
        let mut style = wash();
        style.selection = Some(Arc::new(Selection::polygon(vec![
            Point { x: 129., y: 40. }, Point { x: 130., y: 40. }, Point { x: 130., y: 160. }, Point { x: 129., y: 160. },
        ]).unwrap()));
        let contact = blue([129.5, 100.], 12.);
        held_mark(&mut r, &layer, EXTENT, contact, stroke_of(&layer, style, 1, &contact), true);
        for _ in 0..4 { std::thread::sleep(Duration::from_millis(20)); idle(&mut r, &layer); }
        let after_flow = live_pixels(&r, target, [0, 0]);
        let other_sel = Arc::new(Selection::polygon(vec![
            Point { x: 200., y: 200. }, Point { x: 220., y: 200. }, Point { x: 220., y: 220. }, Point { x: 200., y: 220. },
        ]).unwrap());
        crate::test_support::submit_encoded(&mut r, |r, enc| r.selection_clip.prepare(&r.device, enc, EXTENT, &other_sel).unwrap());
        std::thread::sleep(Duration::from_millis(20));
        idle(&mut r, &layer);
        let after_rebake = live_pixels(&r, target, [0, 0]);
        for pixels in [&after_flow, &after_rebake] {
            let mut inside = 0usize;
            for (i, (&px, &orig)) in pixels.iter().zip(&before).enumerate() {
                let (x, y) = (i % crate::PAGE_SIZE as usize, i / crate::PAGE_SIZE as usize);
                if x == 129 && (40..160).contains(&y) { inside += usize::from(px.map(f32::to_bits) != orig.map(f32::to_bits)); }
                else { assert_eq!(px.map(f32::to_bits), orig.map(f32::to_bits), "{pitch:?} outside ({x},{y})"); }
            }
            assert!(inside >= 10, "{pitch:?} strip painted {inside}");
        }
    }
    for y in [128.0f32, 132.0] {
        let mut rt = pinned_renderer(Default::default()).unwrap();
        rt.wet = super::Wet::new(super::CellPitch::Coarse);
        let doc = paint_document(EXTENT, "8px tapered 32px seam");
        let style = DabStyle::for_brush(&layer_core::default_brush(DefaultBrushPreset::WatercolorDetail), StrokeTool::Brush);
        let dabs: Vec<_> = (0..12).map(|k| {
            let p = (k as f32 + 1.) / 12.;
            let mut d = blue([212. + k as f32 * 8., y], 16. * (0.35 + 0.65 * p));
            d.contact[0] = 0.25 + 0.75 * p; d
        }).collect();
        let mut stroke = DabBatch { dab_count: 12, damage: dabs.iter().map(|d| d.bounds()).reduce(|a, b| a.union(b)).unwrap(), ..stroke_of(&doc, style, 1, &dabs[0]) };
        stroke.style.diameter = 32.;
        submit_ready(&mut rt, FramePacket { dabs: &dabs, dab_batches: &[stroke], ..packet(doc.scene(), EXTENT) }).unwrap();
        for tile in [[0, 0], [1, 0]] {
            let px = live_pixels(&rt, target(&doc), tile);
            assert!(px.iter().flatten().all(|c| c.is_finite()) && px.iter().any(|c| c[3] > 0.05));
        }
    }
    let mut rn = pinned_renderer(Default::default()).unwrap();
    rn.wet = super::Wet::new(super::CellPitch::Coarse);
    let doc = paint_document(EXTENT, "8px neighbour reach margin");
    let tgt = target(&doc);
    let mut seed_style = drying();
    seed_style.transport.as_mut().unwrap().water_load = 0.65;
    let seed = blue([274., 128.], 18.);
    let seed_dabs = [seed; 4];
    let seed_batch = DabBatch { dab_count: 4, ..stroke_of(&doc, seed_style, 1, &seed) };
    submit_ready(&mut rn, FramePacket { dabs: &seed_dabs, dab_batches: &[seed_batch], ..packet(doc.scene(), EXTENT) }).unwrap();
    until(&mut rn, &doc, "seed wash settles", |r| settled(r, tgt));
    let before_east = live_pixels(&rn, tgt, [1, 0]);
    let mut tap_style = wash();
    tap_style.diameter = 10.;
    let tap = ink([219., 128.], 5., [0.9, 0.1, 0.1, 1.]);
    let tap_dabs = [tap; 4];
    let tap_batch = DabBatch { dab_count: 4, stroke_end: false, ..stroke_of(&doc, tap_style, 2, &tap) };
    let paper_before = rn.wet.timeline_mut().paper();
    submit_ready(&mut rn, FramePacket { dabs: &tap_dabs, dab_batches: &[tap_batch], ..packet(doc.scene(), EXTENT) }).unwrap();
    assert_eq!(rn.wet.timeline_mut().paper(), paper_before, "zero-tick tap");
    let forced = |r: &WgpuRasterizer, tile: [u32; 2]| {
        let mut probe = r.wet.target(tgt).unwrap().layer.clone();
        let out = crate::test_support::page_texture(r, wgpu::TextureFormat::Rgba32Float);
        let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
        let mut uploads = crate::Uploads::new(&r.device, 4096);
        let base = r.wet.target(tgt).unwrap().state.bases.get(&tile).and_then(Option::as_ref).map(|base| &base.view);
        probe.bake(&mut encoder, &mut uploads, tile, base, &out.create_view(&Default::default()), false).unwrap();
        uploads.finish(&encoder);
        encoder.submit(&r.queue);
        crate::test_support::complete_device(&r.device);
        float_pixels(r, &out)
    };
    let after_west = live_pixels(&rn, tgt, [0, 0]);
    let after_east = live_pixels(&rn, tgt, [1, 0]);
    assert_ne!(after_east, before_east, "tap at x=218 shifts wet edge on page [1, 0]");
    assert_eq!(after_west, forced(&rn, [0, 0]), "page [0, 0] matches full bake");
    assert_eq!(after_east, forced(&rn, [1, 0]), "page [1, 0] matches full bake");
}

fn worker_clock(r: &mut WgpuRasterizer) -> Arc<std::sync::atomic::AtomicU64> {
    let runtime = Arc::new(std::sync::atomic::AtomicU64::new(1_000_000_000));
    let clock = runtime.clone();
    r.set_runtime_clock(Arc::new(move || clock.load(std::sync::atomic::Ordering::Acquire)));
    runtime
}

fn quiet_repeat_reaches_the_worker_on_its_clock(r: &mut WgpuRasterizer, runtime: &std::sync::atomic::AtomicU64) {
    use crate::frame_demand::{classify, Demand, DemandState, Outlook};
    let mut artwork = layer_core::authored::Artwork::new(EXTENT).unwrap();
    let (_, still) = crate::test_support::add_paint(&mut artwork, "still", EXTENT);
    let layer = Document::from_artwork(artwork).unwrap();
    let contact = blue([200., 200.], 60.);
    submit_ready(r, FramePacket { dabs: &[contact], dab_batches: &[DabBatch { target: still, ..stroke_of(&layer, drying(), 1, &contact) }], ..packet(layer.scene(), EXTENT) }).unwrap();
    until(r, &layer, "the wash freezes and stops asking for frames", |r| frozen(r, still) && !r.outstanding_terms().iter().any(|(term, _)| *term == "watercolor"));
    assert_eq!(r.wet_status().quiet.iter().map(|(target, _)| *target).collect::<Vec<_>>(), vec![still], "the still wash reports quiet at 1 s");
    let armed = r.outlook(crate::Stamp::at(1_000_000_000)).quiet.expect("the quiet repeat is armed").at;
    assert_eq!(armed, 1_000_000_000 + super::wet::QUIET_REPEAT.as_nanos() as u64, "the worker arms the repeat on its runtime clock");
    runtime.store(armed, std::sync::atomic::Ordering::Release);
    let stamp = crate::Stamp::at(armed);
    let worker = |r: &WgpuRasterizer| classify(&DemandState::worker(stamp.ns, Outlook { quiet: r.outlook(stamp).quiet, ..Default::default() }, Default::default()));
    assert_eq!(r.outlook(stamp).quiet.map(|quiet| quiet.at), Some(armed), "the armed deadline does not move when the runtime clock reaches it");
    assert_eq!(worker(r), Demand::Runnable);
    assert_eq!(r.wet_status().quiet.iter().map(|(target, _)| *target).collect::<Vec<_>>(), vec![still], "the timer's wake alone delivers the repeat");
    assert_eq!(worker(r), Demand::Due(armed + super::wet::QUIET_REPEAT.as_nanos() as u64), "the delivered repeat rearms, so the same instant schedules no second turn");
}

#[test]
fn a_quiet_repeat_armed_on_the_runtime_clock_is_due_when_that_clock_alone_reaches_it() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let runtime = worker_clock(&mut r);
    quiet_repeat_reaches_the_worker_on_its_clock(&mut r, &runtime);
}

#[test]
fn astra12_an_adopted_color_candidate_arms_and_delivers_the_wet_quiet_repeat_on_the_worker_clock() {
    let mut current = pinned_renderer(Default::default()).unwrap();
    let runtime = worker_clock(&mut current);
    let mut adopted = current.color_candidate_staged(Default::default()).unwrap();
    drop(current);
    adopted.set_gpu_clock(Arc::new(|| 0));
    adopted.finish_startup_catalog();
    quiet_repeat_reaches_the_worker_on_its_clock(&mut adopted, &runtime);
}

#[test]
fn an_elapsed_quiet_deadline_waits_for_the_wash_drain_its_report_needs_and_the_report_after_the_drain_rearms_it() {
    use crate::frame_demand::{classify, Deadline, Demand, DemandState, Input, Outlook};
    let mut r = pinned_renderer(Default::default()).unwrap();
    let origin = web_time::Instant::now();
    let runtime = move || 1_000_000_000_000 + origin.elapsed().as_nanos() as u64;
    r.set_runtime_clock(Arc::new(runtime));
    let mut artwork = layer_core::authored::Artwork::new(EXTENT).unwrap();
    let (_, still) = crate::test_support::add_paint(&mut artwork, "still", EXTENT);
    let layer = Document::from_artwork(artwork).unwrap();
    let contact = blue([200., 200.], 60.);
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[DabBatch { target: still, ..stroke_of(&layer, drying(), 1, &contact) }], ..packet(layer.scene(), EXTENT) }).unwrap();
    until(&mut r, &layer, "the first wash freezes and stops asking for frames", |r| frozen(r, still) && !r.outstanding_terms().iter().any(|(term, _)| *term == "watercolor"));
    assert_eq!(r.wet_status().quiet.iter().map(|(target, _)| *target).collect::<Vec<_>>(), vec![still], "the still wash reports quiet once");
    let stamp = || crate::Stamp::at(runtime());
    let quiet = |r: &WgpuRasterizer| Outlook { quiet: r.outlook(stamp()).quiet, ..Default::default() };
    let worker = |outlook: Outlook| classify(&DemandState::worker(stamp().ns, outlook, Default::default()));
    std::thread::sleep(Duration::from_millis(2100));
    let gate = Arc::new(std::sync::atomic::AtomicBool::new(false));
    r.background_ready = gate.clone();
    r.wash_work = Some(super::WashWork::new(crate::submission::CommandEncoder::new(&r.device, &Default::default()), web_time::Instant::now(), None, r.drawn, packet(layer.scene(), EXTENT)));
    assert!(!r.wash_drain_ready(), "the staged wash work waits for its drain gate");
    let due = r.outlook(stamp()).quiet.expect("the still wash's quiet repeat is due");
    assert!(due.at <= stamp().ns);
    assert_eq!(due.need, Some(Input::Gpu), "while wash work is staged the wet report cannot advance quiet, so the deadline waits for the drain");
    assert_eq!(worker(quiet(&r)), Demand::Blocked(Input::Gpu), "an elapsed quiet deadline the worker cannot act on parks it on the drain");
    assert!(r.wet_status().quiet.is_empty(), "the report taken while wash work is staged consumes no quiet");
    assert_eq!(r.outlook(stamp()).quiet, Some(due), "so the deadline is unchanged and still waits for the drain");
    gate.store(true, std::sync::atomic::Ordering::Release);
    drop(r.wash_work.take());
    let ready = r.outlook(stamp()).quiet.filter(|quiet| quiet.at <= stamp().ns);
    if let Some(Deadline { need, .. }) = ready {
        assert_eq!(need, None, "after the drain the report can act on the deadline");
        assert_eq!(worker(quiet(&r)), Demand::Runnable);
        assert_eq!(r.wet_status().quiet.iter().map(|(target, _)| *target).collect::<Vec<_>>(), vec![still], "the report consumes the deadline");
    }
    assert!(r.outlook(stamp()).quiet.is_none_or(|quiet| quiet.at > stamp().ns), "a consumed quiet deadline is re-armed in the future");
    assert!(!matches!(worker(quiet(&r)), Demand::Runnable), "and no longer runs the worker");
}

#[test]
fn wash_chunks_shrink_to_one_display_period_of_gpu_work_on_a_slow_queue_and_grow_back_on_a_fast_one() {
    let period = 16_666_667u64;
    let most = [crate::submission::CommandEncoder::WASH_GROUPS, crate::submission::CommandEncoder::WASH_VISITS];
    for picos_per_visit in [5u64, 2_000, 4_000, 10_000, 40_000, 400_000, 2_000_000] {
        let cost = |visits: u32| u64::from(visits) * picos_per_visit / 1000;
        let halvings = (cost(most[1]) as f64 / period as f64).log2().ceil().max(0.) as usize;
        for sample in [most[1] / 1000, most[1] / 10, most[1]] {
            let mut budget = super::WashBudget::new(Arc::new(|| 0));
            budget.observe(cost(sample), f64::from(sample) / f64::from(most[1]), period);
            for chunk in 0..64 {
                let visits = budget.limit()[1];
                assert!(cost(visits) <= period + period / 1000 || chunk < halvings,
                    "{picos_per_visit} ps per visit after a {sample}-visit sample: chunk {chunk} queues {} ns of GPU work ahead of the next frame", cost(visits));
                budget.observe(cost(visits), f64::from(visits) / f64::from(most[1]), period);
            }
            if picos_per_visit == 5 { assert_eq!(budget.limit(), most, "a fast queue keeps the full wash load"); }
        }
    }
}

#[test]
fn a_long_charge_that_carried_a_small_share_of_the_cap_says_nothing_about_wash_cost() {
    let period = 16_666_667u64;
    let most = crate::submission::CommandEncoder::WASH_VISITS;
    let mut budget = super::WashBudget::new(Arc::new(|| 0));
    for carried in [0., 1. / 4096., 1. / 1024., 1. / 33.] {
        budget.observe(period * 3 / 2, carried, period);
        assert_eq!(budget.limit()[1], most, "a {carried} share of a full cap that took 25 ms is fixed overhead, not wash work");
    }
    budget.observe(period * 3 / 2, 1. / 32., period);
    assert!(budget.limit()[1] < most, "a thirty-second of the cap is enough to count");
    let cap = budget.limit()[1];
    budget.observe(1_000_000, f64::from(cap) / f64::from(most) / 64., period);
    assert_eq!(budget.limit()[1], cap, "and a short charge that carried little does not grow it");
}

#[test]
fn a_long_charge_that_carried_the_whole_cap_shrinks_it_in_proportion_but_at_most_by_half() {
    let period = 16_666_667u64;
    let most = crate::submission::CommandEncoder::WASH_VISITS;
    let after = |charge: u64| {
        let mut budget = super::WashBudget::new(Arc::new(|| 0));
        budget.observe(charge, 1., period);
        budget.limit()[1]
    };
    let near = |visits: u32, expected: f64| (f64::from(visits) - expected).abs() <= 1.;
    assert!(near(after(period * 5 / 4), f64::from(most) * 0.8), "{}", after(period * 5 / 4));
    assert!(near(after(period * 3 / 2), f64::from(most) / 1.5), "{}", after(period * 3 / 2));
    assert_eq!(after(period * 2), most / 2);
    assert_eq!(after(period * 40), most / 2, "one outlier cannot take more than half");
}

#[test]
fn a_collapsed_cap_regrows_to_the_full_load_within_a_few_short_washes() {
    let period = 16_666_667u64;
    let most = crate::submission::CommandEncoder::WASH_VISITS;
    let mut budget = super::WashBudget::new(Arc::new(|| 0));
    while budget.limit()[1] > 22_504 { budget.observe(period * 4096, 1., period); }
    let mut caps = vec![budget.limit()[1]];
    for _ in 0..4 {
        budget.observe(1_500_000, f64::from(caps[caps.len() - 1]) / f64::from(most), period);
        caps.push(budget.limit()[1]);
    }
    assert!(caps.windows(2).all(|pair| pair[1] <= pair[0] * 4 + 1) && caps[4] == most, "a 1.5 ms wash of the whole cap grows it fourfold each time: {caps:?}");
}

#[test]
fn small_washes_that_finish_well_within_the_period_lift_a_floored_cap_toward_what_fits() {
    let period = 16_666_667u64;
    let most = crate::submission::CommandEncoder::WASH_VISITS;
    let mut budget = super::WashBudget::new(Arc::new(|| 0));
    while budget.limit()[1] > most / 1024 { budget.observe(period * 4096, 1., period); }
    let floor = budget.limit()[1];
    let caps: Vec<_> = (0..6).map(|_| {
        budget.observe(1_000_000, f64::from(budget.limit()[1]) / f64::from(most) / 2., period);
        budget.limit()[1]
    }).collect();
    assert!(caps.windows(2).all(|pair| pair[1] <= pair[0] * 4 + 1) && caps[0] > floor && caps[5] == most,
        "washes carrying half the cap in 1 ms quadruple it each time up to the full load: {floor} then {caps:?}");
}

fn pinned_renderer(color: layer_core::color::DocumentColor) -> Result<WgpuRasterizer, crate::GpuRasterError> {
    let mut renderer = WgpuRasterizer::new_native_headless(color)?;
    renderer.set_gpu_clock(Arc::new(|| 0));
    pollster::block_on(renderer.device.compilation().unwrap().prepare_all(super::pipelines(&renderer).deferred_kernels())).unwrap();
    Ok(renderer)
}

#[test]
fn coarse_packed_batch_slot_reuse_full_first_bake_preserves_underpaint_outside_wash_and_capture() {
    let extent = [1024, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    r.wet = super::Wet::new(super::CellPitch::Coarse);
    let mut doc = paint_document(extent, "8px slot reuse over underpaint");
    let tgt = target(&doc);
    let underpaint = [0.12, 0.72, 0.88, 1.0];
    let bg_dabs = [ink([128., 128.], 220., underpaint), ink([896., 128.], 220., underpaint)]
        .map(|dab| layer_render::Dab { previous_contact: [0.; 4], ..dab });
    let bg_batch = DabBatch {
        dab_count: 2,
        damage: bg_dabs[0].bounds().union(bg_dabs[1].bounds()),
        ..stroke_of(&doc, dry(), 1, &bg_dabs[0])
    };
    submit_pending(&mut r, FramePacket { dabs: &bg_dabs, dab_batches: &[bg_batch], ..packet(doc.scene(), extent) });
    let baseline = live_pixels(&r, tgt, [0, 0]);
    let expected_cyan = at(&baseline, [250, 48]);
    assert!(expected_cyan[2] > 0.7 && expected_cyan[0] < 0.25, "underpaint is cyan: {expected_cyan:?}");

    let red = ink([1014., 48.], 24., [0.95, 0.05, 0.02, 1.]);
    let red_dabs = [red; 6];
    let red_batch = DabBatch { dab_count: 6, stroke_end: true, ..stroke_of(&doc, drying(), 2, &red) };
    submit_ready(&mut r, FramePacket { dabs: &red_dabs, dab_batches: &[red_batch], composite_all: false, ..packet(doc.scene(), extent) }).unwrap();
    let donor = at(&live_pixels(&r, tgt, [3, 0]), [250, 48]);
    assert!(difference(&[donor], &[expected_cyan]) > 0.3, "batch slot 0 donor tile [3, 0] glazed red at (250, 48): {donor:?}");
    let donor_slot = r.wet.target(tgt).unwrap().layer.slot([3, 0]).unwrap();
    assert_eq!(r.wet.target(tgt).unwrap().layer.prep_slots[0], donor_slot, "donor tile [3, 0] occupied batch slot 0");

    let mut small = wash();
    small.diameter = 20.;
    let blue_dab = ink([80., 20.], 10., [0.05, 0.1, 0.95, 1.]);
    let blue_dabs = [blue_dab; 4];
    let blue_batch = DabBatch { dab_count: 4, stroke_end: true, ..stroke_of(&doc, small, 3, &blue_dab) };
    submit_ready(&mut r, FramePacket { dabs: &blue_dabs, dab_batches: &[blue_batch], composite_all: false, ..packet(doc.scene(), extent) }).unwrap();
    let reused_slot = r.wet.target(tgt).unwrap().layer.slot([0, 0]).unwrap();
    assert_eq!(r.wet.target(tgt).unwrap().layer.prep_slots[0], reused_slot, "tile [0, 0] reused batch slot 0");

    let live = live_pixels(&r, tgt, [0, 0]);
    assert!(difference(&[at(&live, [80, 20])], &[expected_cyan]) > 0.05, "new wash painted tile [0, 0] inside its support");
    let probe = at(&live, [250, 48]);
    assert!(difference(&[probe], &[expected_cyan]) == 0.0,
        "full first bake reusing batch slot 0 must preserve underpaint at (250, 48): got {probe:?}, expected {expected_cyan:?}");
    for y in 0..crate::PAGE_SIZE {
        for x in 160..crate::PAGE_SIZE {
            assert_eq!(at(&live, [x, y]).map(f32::to_bits), expected_cyan.map(f32::to_bits),
                "pixel ({x},{y}) outside wash on tile [0, 0] must match underpaint");
        }
    }

    hand_off(&mut r, &mut doc);
    idle(&mut r, &doc);
    backed(&doc);
    let mut fresh = reopened(&doc);
    let captured = stored_pixels(&mut fresh, tgt, [0, 0]);
    assert!(difference(&[at(&captured, [250, 48])], &[expected_cyan]) <= STORED,
        "captured tile [0, 0] at (250, 48) must match underpaint: got {:?}", at(&captured, [250, 48]));
    for y in 0..crate::PAGE_SIZE {
        for x in 160..crate::PAGE_SIZE {
            assert!(difference(&[at(&captured, [x, y])], &[expected_cyan]) <= STORED,
                "captured pixel ({x},{y}) outside wash must match underpaint");
        }
    }
}

#[test]
fn slow_drying_scales_forced_freeze_and_updates_live_washes() {
    use layer_core::WatercolorDrying;

    let mut r = pinned_renderer(Default::default()).unwrap();
    let slow = WatercolorDrying::timed(WatercolorDrying::MAX_SECONDS).evaporation();
    r.set_watercolor_evaporation(slow);
    let mut layer = paint_document(EXTENT, "slow forced freeze");
    draw(&mut r, &mut layer, wash(), 1, blue([200., 200.], 60.), false);
    let target = target(&layer);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(!frozen(&r, target));
    assert_eq!(r.wet.target(target).unwrap().layer.evaporation().to_bits(), slow.to_bits());
    assert!(!r.wet.target(target).unwrap().layer.step_params_dirty());

    let paper = r.wet.timeline_mut().paper();
    let inked = r.wet.target(target).unwrap().state.inked;
    r.wet.timeline_mut().age(inked + 25 * 360 - paper);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(!frozen(&r, target), "slow drying wash must stay wet past twenty paper seconds");

    let paper = r.wet.timeline_mut().paper();
    r.wet.timeline_mut().age(inked + 120 * 360 - paper);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(!frozen(&r, target), "300s drying wash must stay wet past 120 paper seconds");

    let paper = r.wet.timeline_mut().paper();
    r.wet.timeline_mut().age(inked + 300 * 360 - paper);
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(frozen(&r, target), "slow drying wash freezes once scaled progress reaches the cap");

    let fast = WatercolorDrying::timed(WatercolorDrying::MIN_SECONDS).evaporation();
    draw(&mut r, &mut layer, wash(), 2, blue([300., 300.], 40.), false);
    r.set_watercolor_evaporation(fast);
    assert_eq!(r.wet.target(target).unwrap().layer.evaporation().to_bits(), fast.to_bits());
    assert!(r.wet.target(target).unwrap().layer.step_params_dirty());
    std::thread::sleep(Duration::from_millis(20));
    idle(&mut r, &layer);
    assert!(!r.wet.target(target).unwrap().layer.step_params_dirty());
    r.set_watercolor_evaporation(fast);
    assert!(!r.wet.target(target).unwrap().layer.step_params_dirty());

    let mut replacement = pinned_renderer(Default::default()).unwrap();
    replacement.adopt_committed_pages(&mut r);
    assert_eq!(replacement.watercolor_evaporation().to_bits(), fast.to_bits());
}

#[test]
fn fine_watercolor_edges_do_not_darken_and_subcell_hairlines_stay_shift_invariant() {
    use layer_core::{color::RgbSpace, DocumentNames, EffectValue, PortableId, TextureSource};
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenPhase, SampleFlags, ViewTransform, input_queue};
    use crate::test_support::{pen, view, wait_until};

    let extent = [800, 400];
    let blue_rgb = [0x2f, 0x5a, 0xa8].map(|c| RgbSpace::Srgb.decode(f64::from(c) / 255.) as f32);
    let render = |preset: DefaultBrushPreset, diameter: Option<f32>, ys: &[(f32, f32)]| -> Vec<u8> {
        let mut doc = Document::new(PortableId::random(), extent[0], extent[1], DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
        let mut paper = doc.paper(None).texture;
        if let TextureSource::Program(instance) = &mut paper {
            let seed = instance.program.parameters.iter().position(|p| p.key.as_ref() == "seed").unwrap();
            instance.values[seed] = EffectValue::Number(7.);
        }
        doc.set_paper_texture(Some(paper));
        let renderer = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
        let (mut input, consumer) = input_queue(4096);
        let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
        let mut brush = layer_core::default_brush(preset);
        if let Some(d) = diameter { brush.diameter = d; }
        brush.color_rgba_linear = [blue_rgb[0], blue_rgb[1], blue_rgb[2], 1.];
        engine.set_brush(brush).unwrap();
        engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
        let mut clock = 1_000_000_000u64;
        let settle = |engine: &mut CanvasEngine<WgpuRasterizer>, clock: &mut u64| {
            wait_until("watercolor stroke settles", || {
                *clock += 16_666_667;
                engine.render_frame_for(*clock, *clock + 16_666_667).unwrap();
                engine.backend_mut().wait_idle().unwrap();
                if engine.has_pending_input() || engine.has_pending_document_edits() { Err(()) } else { Ok(()) }
            });
        };
        settle(&mut engine, &mut clock);
        let mut seq = 0u64;
        for &(y, level) in ys {
            let start = clock + 16_666_667;
            let count = 288u64;
            let mut frame = start;
            for i in 0..=count {
                let t = i as f32 / count as f32;
                let x = 80. + 640. * t;
                let pressure = (level * (t / 0.06).min((1. - t) / 0.06).clamp(0.1, 1.)).clamp(0.01, 1.);
                let ts = start + i * 1_000_000_000 / 240;
                seq += 1;
                let mut ev = pen(seq, if i == 0 { PenPhase::Down } else if i == count { PenPhase::Up } else { PenPhase::Move }, [x, y], SampleFlags::PRIMARY);
                ev.timestamp_ns = ts;
                ev.pressure = pressure;
                input.push(ev).unwrap();
                if ts >= frame || i == count {
                    engine.render_frame_for(ts, ts + 16_666_667).unwrap();
                    engine.backend_mut().wait_idle().unwrap();
                    frame = ts + 16_666_667;
                }
                clock = ts;
            }
            for _ in 0..12 { clock += 16_666_667; engine.render_frame_for(clock, clock + 16_666_667).unwrap(); }
            settle(&mut engine, &mut clock);
        }
        for _ in 0..40 { clock += 16_666_667; engine.render_frame_for(clock, clock + 16_666_667).unwrap(); }
        settle(&mut engine, &mut clock);
        engine.backend_mut().readback_srgb_rgba8().unwrap()
    };
    let row_min_luma = |rgba: &[u8], y: usize| -> f32 {
        (150..650usize).map(|x| {
            let p = &rgba[(y * extent[0] as usize + x) * 4..][..4];
            0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
        }).fold(255.0f32, f32::min)
    };
    let col_od = |rgba: &[u8], y0: usize, y1: usize| -> f64 {
        (150..650usize).map(|x| {
            (y0..y1).map(|y| {
                let p = &rgba[(y * extent[0] as usize + x) * 4..][..4];
                let luma = (0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])) / 255.;
                -luma.clamp(1e-4, 1.).ln()
            }).sum::<f64>()
        }).sum::<f64>() / 500.
    };

    for (preset, edges, interior) in [
        (DefaultBrushPreset::Rigger, [299usize, 304], 301..=302),
        (DefaultBrushPreset::WatercolorDetail, [295, 308], 300..=303),
    ] {
        let rgba = render(preset, None, &[(302., 0.55)]);
        let core_min = interior.map(|y| row_min_luma(&rgba, y)).fold(255.0f32, f32::min);
        for edge in edges {
            let edge_min = row_min_luma(&rgba, edge);
            assert!(
                edge_min >= core_min - 8.0,
                "{preset:?} edge y={edge} min luma {edge_min:.1} darkened below core {core_min:.1}"
            );
        }
    }

    let fine = render(DefaultBrushPreset::WatercolorDetail, Some(4.), &[(200., 0.20), (242., 0.20)]);
    let boundary_od = col_od(&fine, 196, 205);
    let center_od = col_od(&fine, 238, 247);
    assert!(boundary_od >= 0.55 && center_od >= 0.55, "hairline washed out: boundary={boundary_od:.2} center={center_od:.2}");
    assert!((boundary_od - center_od).abs() <= 0.12 * center_od, "hairline not shift-invariant: boundary={boundary_od:.2} center={center_od:.2}");
}

#[test]
fn a_refused_threaded_wash_lift_closes_at_the_accepted_ordinal() {
    for lift_in_its_own_frame in [false, true] { close_a_refused_wash(lift_in_its_own_frame); }
}

fn close_a_refused_wash(lift_in_its_own_frame: bool) {
    let extent = WIDE;
    let layer = paint_document(extent, "withdrawn wash lift");
    let mut r = crate::memory::memory_tests::renderer(layer.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() }).unwrap();
    let target = target(&layer);
    let stroke = StrokeId(1);
    let ink = blue([100., 100.], 30.);
    let first = DabBatch { stroke_end: false, ..stroke_of(&layer, wash(), stroke.0, &ink) };
    submit_ready(&mut r, FramePacket {
        dabs: &[ink], dab_batches: std::slice::from_ref(&first),
        ..packet(layer.scene(), extent)
    }).unwrap();
    let mark = r.wet.watermark(target).unwrap();
    assert_eq!((mark.stroke, mark.accepted, mark.closed), (stroke, 1, false));

    let mut dabs = vec![blue([1500., 1500.], 30.), blue([1800., 1800.], 30.)];
    let mut batches = vec![
        DabBatch { stroke_start: false, first_stroke_dab: 1, damage: dabs[0].bounds(), ..first.clone() },
        DabBatch { stroke_start: false, stroke_end: true, first_dab: 1, first_stroke_dab: 2,
            damage: dabs[1].bounds(), ..first },
    ];
    let _held = crate::memory::memory_tests::pin_every_free_byte(&mut r);
    let shown = if lift_in_its_own_frame { 1 } else { batches.len() };
    let refused = submit_ready(&mut r, FramePacket { dabs: &dabs, dab_batches: &batches[..shown], ..packet(layer.scene(), extent) });
    if lift_in_its_own_frame { batches.remove(0); }
    assert!(matches!(refused, Err(crate::GpuRasterError::StrokeMemory)), "the unsubmitted lift needs room for new wash tiles: {refused:?}");
    let refusal = r.take_refused_stroke().unwrap();
    assert_eq!(refusal, layer_render::Refusal { stroke, drawn: 1, hits: 0 });
    assert!(layer_render::withdraw_stroke(&mut batches, &mut dabs, refusal.stroke, refusal.drawn != 0));
    assert!(dabs.is_empty() && batches.len() == 1 && batches[0].stroke_end && batches[0].dab_count == 0);

    submit_ready(&mut r, FramePacket {
        dabs: &dabs, dab_batches: &batches,
        ..packet(layer.scene(), extent)
    }).unwrap();
    assert_eq!(batches[0].first_stroke_dab, if lift_in_its_own_frame { 2 } else { 1 });
    assert_eq!(r.wet.watermark(target), Some(Watermark { stroke, accepted: 1, closed: true }));
}

fn stamp_close_with_wash_growth(room_for: impl FnOnce(u64) -> u64, expected_growth: bool, backed: bool) {
    let extent = EXTENT;
    let mut artwork = layer_core::authored::Artwork::new(extent).unwrap();
    let (_, a) = crate::test_support::add_paint(&mut artwork, "Wash", extent);
    let (_, b) = crate::test_support::add_paint(&mut artwork, "Stamp", extent);
    let mut doc = Document::from_artwork(artwork).unwrap();
    let grown = [1, 1];
    if backed {
        use layer_core::raster::{RasterData, RasterTile, TileBlob, TileKey, TILE_SIZE};
        let descriptor = doc.composition().color.paint_descriptor();
        let tile = RasterTile::backed(TileBlob::encode(descriptor, &vec![0; descriptor.byte_len([TILE_SIZE; 2]).unwrap()]).unwrap());
        let SourceTarget::Paint(wash_handle) = a else { unreachable!() };
        doc.artwork.paint.get_mut(wash_handle).unwrap().raster = RasterRevision::backed(RasterData {
            tiles: [(TileKey { plane: RasterPlane::Color, coordinate: grown }, tile)].into_iter().collect(), watercolor: None,
        });
    }
    let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
        layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() }).unwrap();
    let contact = blue([100., 100.], 30.);
    let wash_batch = DabBatch { stroke_id: StrokeId(1), style: wash(), damage: contact.bounds(), ..batch(a) };
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[wash_batch], ..packet(doc.scene(), extent) }).unwrap();
    let stamp_batch = DabBatch { stroke_id: StrokeId(2), style: dry(), damage: contact.bounds(), stroke_end: false, ..batch(b) };
    assert!(stamp_batch.style.is_stamp());
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: std::slice::from_ref(&stamp_batch), commit_rasters: false, ..packet(doc.scene(), extent) }).unwrap();
    assert_eq!(r.drawn.prefix().map(|(stroke, _)| stroke), Some(StrokeId(2)));
    r.wet.request(a, grown);
    let lift = DabBatch { first_stroke_dab: 1, stroke_start: false, stroke_end: true, dab_count: 0, damage: layer_core::Rect::EMPTY, ..stamp_batch };
    let frame = FramePacket { dab_batches: &[lift], ..packet(doc.scene(), extent) };
    let plan = r.plan_wet(frame, false);
    assert_eq!(plan.bytes, 0);
    assert!(plan.growth > 0 && plan.outputs.contains(&(a, grown)));
    assert!(r.wet.target(a).unwrap().layer.slot(grown).is_none());
    if backed {
        assert!(r.paint_layers.iter().find(|layer| layer.id == a).is_none_or(|layer| layer.pages.iter().all(|page| page.coordinate != grown)),
            "growth needs a backed color input that is not already painted into a resident page");
    }

    let room = room_for(plan.growth);
    let display_room = r.scene_tiers.display.limit().saturating_sub(r.scene_tiers.display.used());
    let _display = r.scene_tiers.display.charge(display_room.saturating_sub(room));
    r.publish_memory();
    r.factory.memory_budget().flush_reports();
    r.refresh_memory_limits();
    let available = r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
    let _hold = r.raster_tiers.paint.charge(available.saturating_sub(room));
    assert_eq!(r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used()), room);

    submit_ready(&mut r, frame).unwrap();
    assert!(!r.lane_refuses(StrokeId(2)), "the stamp closes even when optional wash growth has no output room");
    assert_eq!(r.wet.target(a).unwrap().layer.slot(grown).is_some(), expected_growth,
        "the wash grows only if its simulation and color output have ordinary room");
}

#[test]
fn a_zero_dab_stamp_close_does_not_fund_another_wash_growth() {
    stamp_close_with_wash_growth(|simulation| simulation, false, false);
}

#[test]
fn a_clipped_wash_growth_cannot_refuse_another_stroke_close() {
    stamp_close_with_wash_growth(|_| 0, false, false);
}

#[test]
fn a_wash_grows_into_backed_paint_when_a_stamp_closes_with_ordinary_room() {
    stamp_close_with_wash_growth(|simulation| simulation + (32 << 20), true, true);
}

#[test]
fn a_lift_replaying_a_restored_wash_needs_ordinary_admission() {
    let mut r = pinned_renderer(Default::default()).unwrap();
    let layer = paint_document(EXTENT, "restored lift replay");
    let target = target(&layer);
    let root = paint(&layer).raster.clone();
    let contact = blue([100., 100.], 30.);
    let start = DabBatch { stroke_end: false, ..stroke_of(&layer, wash(), 1, &contact) };
    submit_ready(&mut r, FramePacket { dabs: &[contact], dab_batches: &[start], ..packet(layer.scene(), EXTENT) }).unwrap();
    assert_eq!(r.wet.watermark(target), Some(Watermark { stroke: StrokeId(1), accepted: 1, closed: false }));
    assert_eq!(r.drawn.prefix().map(|(stroke, _)| stroke), Some(StrokeId(1)));
    assert!(r.wet.restore_input(target, root.identity(), EXTENT).is_none());

    let lift = DabBatch { stroke_start: false, ..stroke_of(&layer, wash(), 1, &contact) };
    let dabs = [contact];
    let batches = [lift];
    let restored = [(target, root)];
    let frame = FramePacket { dabs: &dabs, dab_batches: &batches, restore_rasters: &restored, ..packet(layer.scene(), EXTENT) };
    r.wet_plan = r.plan_wet(frame, false);
    assert!(r.wet_plan.failure.is_none());
    assert!(r.wet_plan.ops.iter().any(|(_, op)| matches!(op, super::Op::Restore(_, _, false))));
    assert!(r.wet_plan.ops.iter().any(|(_, op)| matches!(op, super::Op::Inject(items) if items == &[(0, 0)])));
    assert!(r.wet_plan.bytes > 0);

    r.begin_frame_memory(frame);
    let mut permission = None;
    r.fund_close(frame, |finalizes_prefix| {
        permission = Some(finalizes_prefix);
        crate::memory::CloseFootprint { capture: 0, finalization: 0 }
    });
    r.end_frame_memory();
    assert_eq!(permission, Some(false), "the restored lift injects a contact and must use ordinary admission");
}

#[test]
fn a_watercolor_stroke_lifted_while_wash_work_is_open_wakes_and_commits_on_frame_demand() {
    use crate::test_support::{pen, view};
    use layer_core::BrushStabilization;
    use layer_engine::{CanvasEngine, InstantFeedbackConfig, PenPhase, SampleFlags, ViewTransform, input_queue};
    use layer_render::FrameDemand;

    let extent = [1024, 1024];
    let doc = paint_document(extent, "waiting watercolor lift");
    let owner = crate::layer_tests::placement::occurrence_id(&doc);
    let mut renderer = pinned_renderer(doc.composition().color).unwrap();
    let (signal, woken) = std::sync::mpsc::channel();
    renderer.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
    let (mut input, consumer) = input_queue(128);
    let mut engine = CanvasEngine::new(renderer, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    engine.set_active_layer(owner).unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: false, ..Default::default() }).unwrap();
    let mut brush = layer_core::default_brush(DefaultBrushPreset::WatercolorWash);
    brush.diameter = 120.;
    brush.stabilization = BrushStabilization { strength: 0., pressure_smoothing: 0., ..brush.stabilization };
    engine.set_brush(brush).unwrap();

    let mut t_ns = 1_000_000_000u64;
    let mut seq = 1u64;
    let push = |input: &mut layer_engine::InputProducer<layer_engine::PenEvent>, seq: &mut u64, phase: PenPhase, pos: [f32; 2], ts: u64| {
        let mut ev = pen(*seq, phase, pos, SampleFlags::PRIMARY);
        *seq += 1;
        ev.timestamp_ns = ts;
        input.push(ev).unwrap();
    };
    let drive_demand = |engine: &mut CanvasEngine<WgpuRasterizer>, t_ns: &mut u64, done: &dyn Fn(&CanvasEngine<WgpuRasterizer>) -> bool| {
        let deadline = Instant::now() + DEADLINE;
        while !done(engine) {
            assert!(
                Instant::now() < deadline,
                "engine hung while waiting on frame_demand={:?} wash_work={} settling={} terms={:?}",
                engine.frame_demand(),
                engine.backend().wash_work.is_some(),
                engine.backend().settling.is_some(),
                engine.backend().outstanding_terms(),
            );
            while woken.try_recv().is_ok() {}
            match engine.frame_demand() {
                FrameDemand::Animate | FrameDemand::Work => {
                    *t_ns += 16_666_667;
                    engine.render_frame_for(*t_ns, *t_ns + 16_666_667).unwrap();
                }
                FrameDemand::Wait => {
                    woken
                        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                        .expect("engine parked on Wait with no wake");
                }
                FrameDemand::WaitUntil(at) => {
                    let wait = at.saturating_duration_since(Instant::now()).min(deadline.saturating_duration_since(Instant::now()));
                    let _ = woken.recv_timeout(wait);
                }
            }
        }
    };

    engine.render_frame_for(t_ns, t_ns + 16_666_667).unwrap();
    push(&mut input, &mut seq, PenPhase::Down, [120., 200.], t_ns + 8_000_000);
    push(&mut input, &mut seq, PenPhase::Move, [260., 200.], t_ns + 16_000_000);
    push(&mut input, &mut seq, PenPhase::Up, [320., 200.], t_ns + 24_000_000);
    drive_demand(&mut engine, &mut t_ns, &|e| {
        e.metrics().committed_strokes >= 1 && !e.has_active_stroke() && !e.has_pending_input() && e.backend().can_capture_raster()
    });

    for _ in 0..11 {
        engine.backend_mut().wash_budget.observe(u64::MAX / 4, 1., STEP_PERIOD.as_nanos() as u64);
    }
    t_ns += 50_000_000;
    push(&mut input, &mut seq, PenPhase::Down, [120., 500.], t_ns);
    drive_demand(&mut engine, &mut t_ns, &|e| e.has_active_stroke() && !e.has_pending_input() && e.backend().can_capture_raster());

    t_ns += 8_000_000;
    push(&mut input, &mut seq, PenPhase::Move, [420., 500.], t_ns);
    t_ns += 16_666_667;
    engine.render_frame_for(t_ns, t_ns + 16_666_667).unwrap();
    assert!(
        engine.backend().wash_work.is_some() && !engine.backend().can_capture_raster(),
        "the watercolor move at floor wash budget must leave wash_work open before pen-up",
    );
    t_ns += 8_000_000;
    push(&mut input, &mut seq, PenPhase::Up, [420., 500.], t_ns);
    assert!(engine.has_active_stroke() && engine.has_pending_input());
    assert_ne!(engine.frame_demand(), FrameDemand::Animate, "waiting pen-up while wash_work is open must not ask for Animate");

    drive_demand(&mut engine, &mut t_ns, &|e| {
        e.metrics().committed_strokes >= 2 && !e.has_active_stroke() && !e.has_pending_input()
    });
    assert!(engine.backend().wash_work.is_none());
}
