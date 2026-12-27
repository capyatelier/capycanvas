use super::*;
use crate::{layer_tests::{placement, transforms::packed}, test_support};
use layer_core::{Document, Selection, SelectionPixels, color::source::rgba8_source};
use layer_render::{CanvasRenderer, RegionSource};

const CASE: &[u8] = include_bytes!("../fixtures/refine_case.bin");
const SMALL: [u32; 2] = [128, 96];
const WIDE: [u32; 2] = [1152, 64];

struct Case {
    extent: [u32; 2],
    picture: Vec<[u8; 4]>,
    opening: Vec<u8>,
    open: Vec<u8>,
    expected: Vec<u8>,
    colors: Vec<[u8; 3]>,
}
impl Case {
    fn small() -> Self {
        let area = (SMALL[0] * SMALL[1]) as usize;
        let (picture, rest) = CASE[20..].split_at(area * 3);
        Self {
            extent: SMALL,
            picture: picture.as_chunks::<3>().0.iter().map(|[r, g, b]| [*r, *g, *b, 255]).collect(),
            opening: rest[..area].into(),
            open: rest[area..area * 2].into(),
            expected: rest[area * 2..area * 3].into(),
            colors: rest[area * 3..area * 6].as_chunks::<3>().0.into(),
        }
    }
    fn wide() -> Self {
        let small = Self::small();
        let area = (SMALL[0] * SMALL[1]) as usize;
        let source = |at: usize| {
            let (x, y) = (at as u32 % WIDE[0], at as u32 / WIDE[0]);
            let (copy, x) = (x / SMALL[0], x % SMALL[0]);
            ((y + 16) * SMALL[0] + if copy % 2 == 1 { SMALL[0] - 1 - x } else { x }) as usize
        };
        let all = 0..(WIDE[0] * WIDE[1]) as usize;
        Self {
            extent: WIDE,
            picture: all.clone().map(|at| small.picture[source(at)]).collect(),
            opening: all.clone().map(|at| small.opening[source(at)]).collect(),
            open: all.map(|at| small.open[source(at)]).collect(),
            expected: CASE[20 + area * 9..].into(),
            colors: Vec::new(),
        }
    }
    fn at(&self, x: u32, y: u32) -> usize { (y * self.extent[0] + x) as usize }
    fn selection(&self, coverage: &[u8]) -> Arc<Selection> {
        let words = packed(self.extent, 4, |x, y| u32::from(coverage[self.at(x, y)]));
        Arc::new(Selection::pixels(Arc::new(SelectionPixels::bytes(self.extent, [0, 0, self.extent[0], self.extent[1]], words).unwrap())))
    }
    fn document(&self) -> Document {
        let mut document = placement::paint_document(self.extent, "Refine edge");
        placement::set_source(&mut document, rgba8_source(self.extent, |x, y| self.picture[self.at(x, y)]));
        document
    }
    fn request(&self, document: &Document, request_id: u64) -> RefineEdgeRequest {
        RefineEdgeRequest {
            request_id,
            source: RegionSource::Source(placement::target(document)),
            opening: self.selection(&self.opening),
            open: self.selection(&self.open),
            colors: false,
        }
    }
    fn shown(&self) -> (WgpuRasterizer, Document) {
        let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
        let document = self.document();
        flat_areas_tests::frame(&mut r, &document, self.extent);
        (r, document)
    }
    fn results(&self) -> Vec<RefineEdgeResult> {
        let (mut r, document) = self.shown();
        self.refined(&mut r, &document)
    }
    fn start(&self, r: &mut WgpuRasterizer, document: &Document, request_id: u64) {
        assert!(r.request_region(RegionTask::RefineEdge(Box::new(self.request(document, request_id)))).unwrap());
    }
    fn refined(&self, r: &mut WgpuRasterizer, document: &Document) -> Vec<RefineEdgeResult> {
        self.start(r, document, 7);
        received(r)
    }
    fn reach_the_solve(&self, r: &mut WgpuRasterizer) {
        test_support::wait_until("the solve never started", || {
            assert!(r.take_region().is_none());
            let job = r.regions.as_ref().unwrap().refine.as_ref().unwrap();
            if job.bytes != 0 && !job.chunks.is_empty() { Ok(()) } else { Err(()) }
        });
    }
    fn coverage(&self, pixels: &SelectionPixels) -> Vec<u8> {
        let stride = self.extent[0].div_ceil(4);
        (0..self.extent[1]).flat_map(|y| (0..self.extent[0]).map(move |x| (x, y))).map(|(x, y)| (pixels.words()[(y * stride + x / 4) as usize] >> (x % 4 * 8)) as u8).collect()
    }
    fn assert_kept(&self, actual: &[u8]) {
        for at in (0..actual.len()).filter(|&at| self.open[at] == 0) { assert_eq!(actual[at], self.opening[at], "closed pixel {at}"); }
    }
    fn assert_close(&self, pixels: &SelectionPixels) {
        let actual = self.coverage(pixels);
        self.assert_kept(&actual);
        let apart: Vec<_> = (0..actual.len()).filter(|&at| self.open[at] != 0).map(|at| u32::from(actual[at].abs_diff(self.expected[at]))).collect();
        let average = f64::from(apart.iter().sum::<u32>()) / apart.len() as f64 / 255.;
        let most = f64::from(*apart.iter().max().unwrap()) / 255.;
        assert!(average <= 0.01 && most <= 0.05, "average {average}, most {most}");
    }
}
fn received(r: &mut WgpuRasterizer) -> Vec<RefineEdgeResult> {
    let mut results = Vec::new();
    while results.last().is_none_or(|result: &RefineEdgeResult| !result.finished) {
        let output = test_support::wait_until("refine edge timed out", || r.take_region().ok_or(())).unwrap();
        let RegionOutput::RefineEdge(result) = output else { panic!("expected a refined edge") };
        results.push(result);
    }
    results
}

#[test]
fn a_small_picture_matches_the_reference_with_its_own_colors() {
    let case = Case::small();
    let (mut r, document) = case.shown();
    let mut request = case.request(&document, 7);
    request.colors = true;
    assert!(r.request_region(RegionTask::RefineEdge(Box::new(request))).unwrap());
    let results = received(&mut r);
    assert_eq!(results.iter().map(|result| (result.finished, result.colors.is_some())).collect::<Vec<_>>(), [(false, false), (true, true)]);
    case.assert_kept(&case.coverage(&results[0].pixels));
    case.assert_close(&results[1].pixels);
    let colors = flat_areas_tests::pixels(results[1].colors.as_ref().unwrap(), case.extent);
    let mut most = 0;
    for (at, [red, green, blue, alpha]) in colors.into_iter().enumerate() {
        assert_eq!(alpha, case.open[at], "alpha of pixel {at}");
        if alpha != 0 { most = [red, green, blue].iter().zip(case.colors[at]).fold(most, |most, (color, expected)| most.max(color.abs_diff(expected))); }
    }
    assert!(most <= 8, "colors differ by {most}/255");
}

#[test]
fn a_large_picture_shows_a_quarter_and_a_working_answer_before_the_full_one() {
    let case = Case::wide();
    let results = case.results();
    assert_eq!(results.iter().map(|result| result.finished).collect::<Vec<_>>(), [false, false, true]);
    for result in &results[..2] { case.assert_kept(&case.coverage(&result.pixels)); }
    case.assert_close(&results[2].pixels);
}

#[test]
fn an_empty_open_area_returns_the_opening_selection() {
    let case = Case { open: vec![0; CASE.len()], ..Case::small() };
    let results = case.results();
    assert_eq!(results.len(), 1);
    assert!(results[0].finished && results[0].colors.is_none());
    assert_eq!(case.coverage(&results[0].pixels), case.opening);
}

#[test]
fn missing_sure_pixels_leave_the_known_side_in_charge() {
    let small = Case::small();
    let area = small.open.len();
    let mean = |case: &Case, actual: &[u8]| {
        let open: Vec<_> = (0..area).filter(|&at| case.open[at] != 0).map(|at| f64::from(actual[at]) / 255.).collect();
        open.iter().sum::<f64>() / open.len() as f64
    };
    let (mut r, document) = small.shown();
    for (name, closed, start) in [("inside", 255, 0), ("outside", 0, 255)] {
        let opening = small.open.iter().map(|&open| if open != 0 { start } else { closed }).collect();
        let case = Case { opening, ..Case::small() };
        let results = case.refined(&mut r, &document);
        let actual = case.coverage(&results.last().unwrap().pixels);
        case.assert_kept(&actual);
        assert!((mean(&case, &actual) - f64::from(closed) / 255.).abs() < 0.1, "only {name} is known: {}", mean(&case, &actual));
    }
    let case = Case { open: vec![255; area], ..Case::small() };
    let actual = case.coverage(&case.refined(&mut r, &document).last().unwrap().pixels);
    assert!(actual.iter().any(|&coverage| coverage < 32) && actual.iter().any(|&coverage| coverage > 223));
}

#[test]
fn transparent_pixels_count_as_white_paper() {
    let small = Case::small();
    let clear = |at: usize| small.open[at] == 0 && small.opening[at] == 0;
    let painted = |color: [u8; 4]| Case { picture: (0..small.picture.len()).map(|at| if clear(at) { color } else { small.picture[at] }).collect(), ..Case::small() };
    let [clear, white] = [[0; 4], [255; 4]].map(|color| {
        let case = painted(color);
        case.coverage(&case.results().last().unwrap().pixels)
    });
    assert_eq!(clear, white);
}

#[test]
fn a_newer_request_replaces_the_running_one() {
    let case = Case::wide();
    let (mut r, document) = case.shown();
    case.start(&mut r, &document, 1);
    let first = test_support::wait_until("refine edge timed out", || r.take_region().ok_or(())).unwrap();
    assert!(matches!(first, RegionOutput::RefineEdge(result) if result.request_id == 1 && !result.finished));
    case.start(&mut r, &document, 2);
    let results = received(&mut r);
    assert!(results.iter().all(|result| result.request_id == 2));
    case.assert_close(&results.last().unwrap().pixels);
}

#[test]
fn a_request_cancelled_in_its_solve_delivers_nothing_and_frees_its_memory() {
    let case = Case::wide();
    let (mut r, document) = case.shown();
    case.start(&mut r, &document, 1);
    case.reach_the_solve(&mut r);
    r.cancel_region();
    assert!(!r.region_pending() && r.regions.as_ref().unwrap().refine.is_none());
    test_support::complete(&r);
    assert!(r.take_region().is_none());
    case.assert_close(&case.refined(&mut r, &document).last().unwrap().pixels);
}

#[test]
fn a_request_without_room_is_refused_and_the_next_one_with_room_succeeds() {
    let case = Case::small();
    let (mut r, document) = case.shown();
    let budget = r.factory.memory_budget().clone();
    let pressure = budget.admit_import(budget.import_headroom_bytes().saturating_sub(64 << 10)).unwrap();
    case.start(&mut r, &document, 1);
    let refused = test_support::wait_until("refine edge timed out", || r.take_region().ok_or(()));
    assert!(matches!(refused, Err(GpuRasterError::StrokeMemory)));
    assert!(!r.region_pending());
    drop(pressure);
    case.assert_close(&case.refined(&mut r, &document).last().unwrap().pixels);
}

#[test]
fn a_device_lost_in_the_solve_ends_the_request_once_with_the_loss() {
    let case = Case::wide();
    let (mut r, document) = case.shown();
    case.start(&mut r, &document, 1);
    case.reach_the_solve(&mut r);
    r.factory.on_device_lost()("Canvas GPU stopped (Unknown): test".into());
    assert!(r.region_step_runnable());
    let lost = GpuRasterError::WaitFailed("Canvas GPU stopped (Unknown): test".into());
    assert!(matches!(r.take_region(), Some(Err(error)) if error == lost));
    assert!(!r.region_pending() && r.take_region().is_none());
}

#[test]
fn a_submission_takes_twice_what_a_quick_one_held_and_quick_light_ones_raise_nothing() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
    let mut chunks = flood::Chunks::default();
    for _ in 0..8 { chunks.op(|_| flood::CHUNK_NANOSECONDS); }
    let start = web_time::Instant::now();
    let at = |milliseconds| start + std::time::Duration::from_millis(milliseconds);
    let mut pace = Pace::default();
    for turn in 0..10 { pace.complete(at(turn), at(turn), 5e5); }
    assert_eq!(pace.pieces, MAX_PIECES);
    let mut held = |pace: &Pace| chunks.next_within(&mut encoder, pace.pieces, pace.limit) / flood::CHUNK_NANOSECONDS;
    assert_eq!(held(&pace), 1.);
    pace.complete(at(20), at(23), flood::CHUNK_NANOSECONDS);
    assert_eq!(held(&pace), 2.);
    pace.complete(at(30), at(60), 2. * flood::CHUNK_NANOSECONDS);
    assert_eq!(held(&pace), 1.);
}

#[test]
fn no_submission_of_a_tall_or_wholly_open_picture_plans_more_than_one_chunk() {
    let r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let pipelines = Pipelines::new(&r.device);
    let masks = [0; 2].map(|_| staging(&r.device, 16));
    for extent in [[1800, 1100], [600, 6000]] {
        let mut chunks = flood::Chunks::default();
        let mut steps = Steps { device: &r.device, pipelines: &pipelines, chunks: &mut chunks };
        let layout = Layout::new(extent, &[[0, 0, extent[0], extent[1]]]);
        let working = layout.levels.len() - 1;
        let grids: Vec<_> = layout.levels.into_iter().enumerate().map(|(level, (size, set))| Grid::new(&r.device, size, set, level == working)).collect();
        steps.located(&masks, layout.crop);
        steps.marked(&grids[working], &masks, layout.crop);
        let quarter = steps.solved_quarter(&grids[working], &layout.open, extent);
        steps.covered(Some(&quarter.1), &masks, layout.crop, extent, &masks[0]);
        let solid = steps.solved_working(&grids[working], quarter, &layout.open, extent);
        for level in (0..working).rev() {
            steps.marked(&grids[level], &masks, layout.crop);
            steps.sharpened(&grids[level], &grids[level + 1], &solid);
        }
        let planned = chunks.planned();
        assert!(planned.len() > 100 && planned.iter().all(|&nanoseconds| nanoseconds <= flood::CHUNK_NANOSECONDS), "{extent:?}: {:?}", planned.iter().copied().fold(0., f64::max));
    }
}

#[test]
fn a_soft_edge_low_in_a_tall_picture_is_found_through_two_halvings() {
    let extent = [2304, 1280];
    let across = |at: u32| 90. - ((at % extent[0]) as f32 - 1300.).hypot((at / extent[0]) as f32 - 1150.);
    let all = 0..extent[0] * extent[1];
    let coverage = |at| (across(at) / 8. + 0.5).clamp(0., 1.);
    let bytes = |value: &dyn Fn(f32) -> bool| all.clone().map(|at| if value(across(at)) { 255 } else { 0 }).collect::<Vec<u8>>();
    let case = Case {
        extent,
        picture: all.clone().map(|at| {
            let mixed = |ours: f32, theirs: f32| (theirs + (ours - theirs) * coverage(at)).round() as u8;
            [mixed(220., 40.), mixed(120., 90.), mixed(60., 160.), 255]
        }).collect(),
        opening: bytes(&|across| across > 3.),
        open: bytes(&|across| across.abs() < 15.),
        expected: all.clone().map(|at| (coverage(at) * 255.).round() as u8).collect(),
        colors: Vec::new(),
    };
    let results = case.results();
    assert_eq!(results.iter().map(|result| result.finished).collect::<Vec<_>>(), [false, false, true]);
    case.assert_close(&results[2].pixels);
}
