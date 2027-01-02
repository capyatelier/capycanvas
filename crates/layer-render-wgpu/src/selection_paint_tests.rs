use super::*;
use layer_render::{SelectionPaint, SelectionPaintMode};

fn request(id: u64, before: Selection, mode: SelectionPaintMode, opacity: f32) -> SelectionPaint {
    let mut contact = dab([1.; 4]);
    contact.radii = [12.; 2];
    contact.flow = 1.;
    contact.hardness = 1.;
    SelectionPaint {
        id,
        before: Arc::new(before),
        mode,
        opacity,
        gray: 0.5,
        gradient: None,
        style: crate::tests::test_style(BrushExecution::Dry),
        dabs: vec![contact],
        enclosed: None,
        area: None,
        finish: false,
        restart: false,
    }
}
pub(crate) fn paint(r: &mut WgpuRasterizer, request: &SelectionPaint) -> Result<bool, GpuRasterError> {
    pollster::block_on(r.compilation.prepare_all(r.recipes.selection_paint.pipelines.iter().chain(r.selection_clip.pipelines()))).unwrap();
    r.paint_selection(request)
}
pub(crate) fn receive(r: &mut WgpuRasterizer, mut request: SelectionPaint) -> Selection {
    request.dabs.clear();
    request.enclosed = None;
    request.finish = true;
    assert!(self::paint(r, &request).unwrap());
    Selection::pixels(crate::test_support::wait_until("selection paint capture timed out", || r.take_selection_paint().ok_or(())).unwrap().pixels)
}
#[test]
fn a_selection_readback_completing_while_the_host_waits_wakes_the_host() {
    let mut r = renderer();
    let (wake, woken) = std::sync::mpsc::channel();
    r.set_preparation_wake(Arc::new(move || { let _ = wake.send(()); }));
    let mut update = request(1, Selection::empty(), SelectionPaintMode::Add, 1.);
    update.finish = true;
    assert!(self::paint(&mut r, &update).unwrap());
    let until = std::time::Instant::now() + READBACK_TIMEOUT;
    let mut turns = 0;
    loop {
        if let Some(result) = r.take_selection_paint() { result.unwrap(); break; }
        turns += 1;
        if r.next_frame() == layer_render::FrameDemand::Wait {
            woken.recv_timeout(std::time::Duration::from_secs(5)).expect("the selection readback never woke the waiting host");
        }
        assert!(std::time::Instant::now() < until, "selection paint capture timed out");
    }
    assert!(turns < 64, "the host asked {turns} times for one readback");
}
pub(crate) fn value(s: &Selection, x: u32, y: u32) -> u8 {
    let layer_core::SelectionShape::Pixels(p) = &s.shape else {
        panic!("pixels")
    };
    ((p.words()[(y * p.extent()[0].div_ceil(4) + x / 4) as usize] >> ((x % 4) * 8)) & 255) as u8
}
fn renderer() -> WgpuRasterizer {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket {reset_layers:true,
        ..packet(paint_document([128;2],"artwork").scene(),[128;2])});
    r
}

#[test]
fn selection_paint_opacity_accumulates_between_contacts_but_not_within_one() {
    let mut r = renderer();
    let idle = r.raster_tiers.paint.used();
    let first = request(1, Selection::empty(), SelectionPaintMode::Add, 0.5);
    assert!(self::paint(&mut r, &first).unwrap());
    assert!(self::paint(&mut r, &first).unwrap());
    assert_eq!(r.raster_tiers.paint.used() - idle, r.selection_painter.as_ref().unwrap().storage_bytes() + r.selection_clip.storage_bytes(),
        "the painting's footprints and capture are charged to the paint tier");
    let first = receive(&mut r, first);
    assert_eq!(value(&first, 64, 64), 128);
    assert_eq!(value(&first, 2, 2), 0);
    let second = request(2, first, SelectionPaintMode::Add, 0.5);
    assert!(self::paint(&mut r, &second).unwrap());
    let second = receive(&mut r, second);
    assert_eq!(value(&second, 64, 64), 192);
    let subtract = request(3, second, SelectionPaintMode::Subtract, 0.5);
    assert!(self::paint(&mut r, &subtract).unwrap());
    let subtract = receive(&mut r, subtract);
    assert_eq!(value(&subtract, 64, 64), 96);
}

#[test]
fn mirrored_selection_contacts_count_once_where_they_meet() {
    let mut r = renderer();
    let guide = layer_core::Symmetry { center: Point { x: 64., y: 64. }, axis: Point { x: 0., y: -1. }, mode: layer_core::SymmetryMode::Mirror, sections: 2 };
    let mut id = 200;
    let mut selected = |symmetry: Option<layer_core::Symmetry>, at: f32, contacts: usize| {
        id += 1;
        let mut paint = request(id, Selection::empty(), SelectionPaintMode::Add, 1.);
        paint.style.rendering.accumulation = layer_core::BrushAccumulation::Flow;
        (paint.dabs[0].center, paint.dabs[0].flow) = (Point { x: at, y: 64. }, 0.01);
        paint.style.symmetry = symmetry.map(|guide| layer_render::DabSymmetry { guide, placed: false });
        paint.dabs = std::iter::repeat_n(paint.dabs[0], contacts).flat_map(|dab| paint.style.placements(dab)).collect();
        paint.style.symmetry.iter_mut().for_each(|symmetry| symmetry.placed = true);
        assert!(self::paint(&mut r, &paint).unwrap());
        receive(&mut r, paint)
    };
    for contacts in [1, 70] {
        let (middle, side) = (selected(None, 64., contacts), selected(None, 30., contacts));
        let (met, apart) = (selected(Some(guide), 64., contacts), selected(Some(guide), 30., contacts));
        for y in 40..88 {
            for x in 40..88 { assert!(value(&met, x, y).abs_diff(value(&middle, x, y)) <= 1, "{contacts} at {x},{y}: {} vs {}", value(&met, x, y), value(&middle, x, y)); }
            for x in 10..50 {
                for copy in [x, 127 - x] { assert!(value(&apart, copy, y).abs_diff(value(&side, x, y)) <= 1, "{contacts} at {copy},{y}"); }
            }
        }
    }
}

#[test]
fn dry_selection_contact_dose_survives_segment_and_update_partitioning() {
    use layer_core::{BrushAccumulation, BrushDryMedia, BrushDryPose};
    let mut r = renderer();
    let mut id = 100;
    for mode in [SelectionPaintMode::Add, SelectionPaintMode::Subtract, SelectionPaintMode::Gray] {
        for (segments, chunk) in [(1, 1), (8, 8), (8, 1)] {
            id += 1;
            let before = if mode == SelectionPaintMode::Subtract { Selection::full() } else { Selection::empty() };
            let mut paint = request(id, before, mode, 0.6);
            paint.gray = 0.35;
            paint.style = preset_style(layer_core::DefaultBrushPreset::Pencil);
            paint.style.rendering.accumulation = BrushAccumulation::Flow;
            let contact = paint.style.contact.as_mut().unwrap();
            contact.paper = 0.;
            contact.pressure_gain = 1.;
            contact.dry = Some(BrushDryMedia { poses: [BrushDryPose { radii: [1.; 2], relief: [0.; 3] }; 3],
                softness: 0.07, loading: 0., corner: 0., relief_offset: 0. });
            let contacts: Vec<_> = (1..=segments).map(|i| {
                let mut d = paint.dabs[0];
                d.center = Point { x: 20.5+88.*i as f32/segments as f32, y: 64.5 };
                d.motion = [88./segments as f32, 0.];
                d.previous = [12., 12., 1., 0.];
                d.contact = [1., 0., 0., 0.];
                d.previous_contact = d.contact;
                d.flow = 0.4;
                d
            }).collect();
            for contacts in contacts.chunks(chunk) {
                paint.dabs = contacts.to_vec();
                assert!(self::paint(&mut r, &paint).unwrap());
            }
            let result = receive(&mut r, paint);
            let alpha = 1.-(-6_f64*0.4).exp();
            let expected = match mode {
                SelectionPaintMode::Add => alpha*0.6,
                SelectionPaintMode::Subtract => 1.-alpha*0.6,
                SelectionPaintMode::Gray => 0.35*alpha*0.6,
            };
            assert!((f64::from(value(&result, 64, 64))-expected*255.).abs() <= 1.,
                "{mode:?} segments={segments} chunk={chunk}: scalar {} vs {}", value(&result, 64, 64), expected*255.);
            assert_eq!(value(&result, 2, 2), if mode == SelectionPaintMode::Subtract { 255 } else { 0 });
        }
    }
}

#[test]
fn selection_paint_overlay_is_coverage_scaled_and_excluded_from_artwork() {
    let mut r = renderer();
    let artwork = r.readback_srgb_rgba8().unwrap();
    let paint = request(1, Selection::empty(), SelectionPaintMode::Add, 0.5);
    assert!(self::paint(&mut r, &paint).unwrap());
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, [128, 128], wgpu::TextureFormat::Rgba8UnormSrgb, "selection overlay reference").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter
        .present(
            &r,
            &target.create_view(&Default::default()),
            view()
            ,
            [1.; 4],
        )
        .unwrap();
    let pixels = page_bytes(&r, &target);
    let center = &pixels[(64 * 128 + 64) * 4..][..4];
    assert!(
        center[0] > center[1] + 15 && center[1] > 180,
        "soft overlay {center:?}"
    );
    r.set_selection_overlay(None);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter
        .present(
            &r,
            &target.create_view(&Default::default()),
            view()
            ,
            [1.; 4],
        )
        .unwrap();
    let baseline = page_bytes(&r, &target);
    assert_eq!(
        &pixels[(10 * 128 + 10) * 4..][..4],
        &baseline[(10 * 128 + 10) * 4..][..4]
    );
    assert_eq!(r.readback_srgb_rgba8().unwrap(), artwork);
}

#[test]
fn cancel_selection_paint_clears_painted_tint_on_retained_target() {
    let mut r = renderer();
    let paint = request(1, Selection::empty(), SelectionPaintMode::Add, 1.0);
    assert!(self::paint(&mut r, &paint).unwrap());
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, [128, 128], wgpu::TextureFormat::Rgba8UnormSrgb, "retained cancel").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter
        .present(&r, &target.create_view(&Default::default()), view(), [1.; 4])
        .unwrap();
    let before = page_bytes(&r, &target);
    let center_before = &before[(64 * 128 + 64) * 4..][..4];
    assert!(center_before[0] > center_before[1] + 15, "painted tint shown {center_before:?}");

    r.cancel_selection_paint();
    let corner = Selection::polygon(vec![
        Point { x: 96., y: 96. },
        Point { x: 120., y: 96. },
        Point { x: 120., y: 120. },
        Point { x: 96., y: 120. },
    ])
    .unwrap();
    r.set_selection_outline(Some(&corner)).unwrap();
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter
        .present(&r, &target.create_view(&Default::default()), view(), [1.; 4])
        .unwrap();
    let after = page_bytes(&r, &target);
    let center_after = &after[(64 * 128 + 64) * 4..][..4];
    let corner_after = &after[(108 * 128 + 108) * 4..][..4];
    let bg_after = &after[(10 * 128 + 10) * 4..][..4];
    assert!(corner_after[0] > corner_after[1] + 15, "new selection tinted {corner_after:?}");
    assert_eq!(center_after, bg_after, "cancelled tint must clear outside new selection");
}


#[test]
fn saved_selection_overlay_uses_working_visibility_without_changing_authored_artwork() {
    use layer_core::{Edit, SavedSelection};
    let mut document = paint_document([128; 2], "artwork");
    let saved = RecordChange::insert(&document.artwork.selections, SavedSelection {
        selection: Selection::full(),
    });
    let value = Occurrence::new(OccurrenceContent::Selection(saved.handle), "Saved coverage");
    let occurrence = RecordChange::insert(&document.artwork.occurrences, value);
    let handle = occurrence.handle;
    let stack = document.composition().result;
    let mut membership = document.artwork.stacks.get(stack).unwrap().clone();
    membership.entries.insert(0, handle);
    let membership = RecordChange::replace(&document.artwork.stacks, stack, Some(membership)).unwrap();
    document.apply(Edit::Batch(vec![Edit::SavedSelection(saved), Edit::Occurrence(occurrence), Edit::Stack(membership)])).unwrap();
    document.working.selection_overlays.visibility.insert(handle, false);
    let authored = document.artwork.clone();
    let mut r = renderer();
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: false, editing: None, color: [1., 0., 0., 0.5], protected: false, saved_protected: false,
    }));
    let base = FramePacket { selection_overlays: Some(&document.working.selection_overlays), ..packet(document.scene(), [128; 2]) };
    crate::test_support::submit_settled(&mut r, base);
    assert!(r.selection_previews.texture.is_none());
    let mut visibility = layer_core::authored::SelectionOverlays {visibility: [(handle,true)].into(), ..Default::default()};
    crate::test_support::submit_settled(&mut r, FramePacket { selection_overlays: Some(&visibility), ..base });
    assert!(r.selection_previews.texture.is_some());
    visibility.visibility.insert(handle, false);
    crate::test_support::submit_settled(&mut r, FramePacket { selection_overlays: Some(&visibility), ..base });
    assert!(r.selection_previews.texture.is_none());
    crate::test_support::submit_settled(&mut r, base);
    assert!(r.selection_previews.texture.is_none());
    visibility.visibility.insert(handle, true);
    crate::test_support::submit_behind_refinement(&mut r, FramePacket { selection_overlays: Some(&visibility), ..base });
    assert!(r.selection_previews.texture.is_some(), "an overlay shown behind unfinished refinement is drawn");
    assert_eq!(document.artwork, authored);
}

#[test]
fn saved_selection_overlays_beyond_one_storage_binding_draw_in_row_bands() {
    use layer_core::{Edit, SavedSelection};
    let extent = [1300, 900];
    let mut document = paint_document(extent, "artwork");
    let stack = document.composition().result;
    let mut visibility = layer_core::authored::SelectionOverlays::default();
    for corners in [[[40., 20.], [1260., 270.], [520., 880.]], [[870., 90.], [1210., 860.], [650., 680.]]] {
        let saved = RecordChange::insert(&document.artwork.selections, SavedSelection {
            selection: Selection::polygon(corners.map(|[x, y]| Point { x, y }).to_vec()).unwrap(),
        });
        let occurrence = RecordChange::insert(&document.artwork.occurrences, Occurrence::new(OccurrenceContent::Selection(saved.handle), "Saved coverage"));
        visibility.visibility.insert(occurrence.handle, true);
        let mut membership = document.artwork.stacks.get(stack).unwrap().clone();
        membership.entries.insert(0, occurrence.handle);
        let membership = RecordChange::replace(&document.artwork.stacks, stack, Some(membership)).unwrap();
        document.apply(Edit::Batch(vec![Edit::SavedSelection(saved), Edit::Occurrence(occurrence), Edit::Stack(membership)])).unwrap();
    }
    let limit = 4 << 20;
    assert!(32 + 5376 * u64::from(extent[1]) > limit, "the whole overlay exceeds one binding");
    let shown = |mut r: WgpuRasterizer| {
        r.set_selection_overlay(Some(layer_render::SelectionOverlay {
            active: false, editing: None, color: [1., 0., 0., 0.5], protected: false, saved_protected: false,
        }));
        crate::test_support::submit_settled(&mut r, FramePacket { selection_overlays: Some(&visibility), ..packet(document.scene(), extent) });
        assert!(r.selection_previews.texture.is_some());
        let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "banded overlay").0;
        let mut presenter = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
        pollster::block_on(presenter.prepare(&r)).unwrap();
        presenter.present(&r, &target.create_view(&Default::default()), crate::test_support::view(extent), [1.; 4]).unwrap();
        page_bytes(&r, &target)
    };
    let banded = shown(limited_renderer(limit));
    let whole = shown(WgpuRasterizer::new_native_headless(Default::default()).unwrap());
    let at = |x: usize, y: usize| &banded[(y * 1300 + x) * 4..][..4];
    assert!(at(600, 300)[0] > at(600, 300)[1] + 15, "inside a saved selection is tinted: {:?}", at(600, 300));
    assert_eq!(at(20, 860)[0], at(20, 860)[1], "outside stays untinted");
    assert!(banded == whole, "banded overlay matches one whole-canvas pass");
}

#[test]
fn selection_gradient_shapes_preserve_scalar_coverage_and_contact_opacity() {
    use layer_core::{GradientShape, ScalarGradient, ScalarGradientStop};
    for shape in GradientShape::ALL {
        for reverse in [false,true] {
            let mut r=renderer();
            let mut paint=request(1,Selection::empty(),SelectionPaintMode::Gray,0.5);
            paint.dabs.clear();
            paint.style.rendering.accumulation=layer_core::BrushAccumulation::Uniform;
            paint.enclosed=Some(Arc::new(Selection::polygon(vec![Point{x:52.,y:52.},Point{x:76.,y:52.},Point{x:76.,y:76.},Point{x:52.,y:76.}]).unwrap()));
            paint.gradient=Some(layer_render::SelectionGradient {
                start:Point {x:64.,y:64.},end:Point {x:80.,y:64.},shape,reverse,
                gradient:ScalarGradient {stops:vec![
                    ScalarGradientStop {position:0.,value:0.2,opacity:0.5},
                    ScalarGradientStop {position:1.,value:0.8,opacity:0.25},
                ]},
            });
            assert!(self::paint(&mut r, &paint).unwrap());
            assert!(self::paint(&mut r, &paint).unwrap());
            let result=receive(&mut r,paint);
            for (x,y) in [(56,64),(64,64),(72,64),(64,70)] {
                let dx=f64::from(x)+0.5-64.;let dy=f64::from(y)+0.5-64.;
                let t=match shape {GradientShape::Linear=>dx/16.,GradientShape::Radial=>dx.hypot(dy)/16.,GradientShape::Reflected=>dx.abs()/16.}.clamp(0.,1.);
                let t=if reverse {1.-t}else{t};
                let expected=((0.2*0.5*(1.-t)+0.8*0.25*t)*0.5*255.).round();
                assert!((f64::from(value(&result,x,y))-expected).abs()<=1.,"{shape:?}/{reverse}/{x},{y}: {} vs {expected}",value(&result,x,y));
            }
            assert_eq!(value(&result,2,2),0);
        }
    }
}

#[test]
fn a_panorama_selection_beyond_one_storage_binding_is_refused_for_memory() {
    let mut r = limited_renderer(512 << 10);
    r.document_extent = [1024, 1024];
    let mut update = request(1, Selection::empty(), SelectionPaintMode::Add, 1.);
    update.dabs[0].center = Point { x: 512., y: 512. };
    update.dabs[0].radii = [300.; 2];
    assert_eq!(self::paint(&mut r, &update), Err(GpuRasterError::StrokeMemory));
}

#[test]
fn a_selection_capture_beyond_the_memory_budget_is_refused_before_its_words_are_copied() {
    let capture = |headroom: u64| {
        let budget = layer_core::MemoryBudget::with_facts(layer_core::MemoryFacts { total_bytes: Some(8 << 30), available_bytes: Some(6 << 30), ..Default::default() });
        let mut r = crate::memory::memory_tests::renderer_in_budget(Default::default(), layer_core::DeviceMemoryFacts { budget_bytes: Some(2 << 30), ..Default::default() }, budget.clone()).unwrap();
        crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "artwork").scene(), [128; 2]) });
        r.document_extent = [65536, 1024];
        budget.raise_required_limit();
        let _elsewhere = budget.admit_import(budget.import_headroom_bytes().saturating_sub(headroom)).unwrap();
        let mut update = request(1, Selection::empty(), SelectionPaintMode::Add, 1.);
        update.finish = true;
        assert!(self::paint(&mut r, &update).unwrap());
        crate::test_support::wait_until("selection paint capture timed out", || r.take_selection_paint().ok_or(())).map(|result| result.pixels.extent())
    };
    assert_eq!(capture(32 << 10), Err(GpuRasterError::StrokeMemory));
    assert_eq!(capture(16 << 20), Ok([65536, 1024]));
}

fn finish_with_settle(r: &mut WgpuRasterizer, update: &SelectionPaint) -> Selection {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        crate::test_support::settle_decodes(r);
        if r.paint_selection(update).unwrap() {
            break;
        }
        r.compilation.drive();
        crate::test_support::complete(r);
        assert!(std::time::Instant::now() < deadline, "selection paint settle timed out");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    Selection::pixels(
        crate::test_support::wait_until("selection paint capture timed out", || r.take_selection_paint().ok_or(()))
            .unwrap()
            .pixels,
    )
}

#[test]
fn paint_area_adds_takes_off_replaces_cleanly_and_covers_drawing_border() {
    let extent = [400, 300];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut doc = paint_document(extent, "artwork");
    crate::layer_tests::placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |_, _| [255; 4]));
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 1.0],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8Unorm, "area preview target").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8Unorm,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    let view = crate::test_support::view(extent);
    let screen_cov = |r: &WgpuRasterizer, presenter: &mut crate::ViewportPresenter| -> Vec<u8> {
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        let bytes = page_bytes(r, &target);
        bytes.as_chunks::<4>().0.iter().map(|px| 255 - px[1]).collect()
    };
    let cov_at = |cov: &[u8], x: u32, y: u32| cov[(y * extent[0] + x) as usize];

    let make_area = |region: [u32; 4], side: u32, inside: &dyn Fn(f32, f32) -> f32| {
        let [rx, ry, rw, rh] = region;
        let [vw, vh] = layer_render::small_shape(rw, rh, side / 4);
        let mut cells = Vec::with_capacity((vw * vh) as usize);
        for cy in 0..vh {
            let y = ry as f32 + (cy as f32 + 0.5) * (rh as f32 / vh as f32);
            for cx in 0..vw {
                let x = rx as f32 + (cx as f32 + 0.5) * (rw as f32 / vw as f32);
                cells.push(inside(x, y));
            }
        }
        Arc::new(layer_render::PaintArea { region, side, cells: Arc::from(cells), settle: None })
    };

    let area1 = make_area([0, 0, 360, 260], 256, &|x, y| {
        let corner = (x < 90. && y < 90.) as u8;
        if corner != 0 { 6.0 } else { 40.0 - (x - 280.0).hypot(y - 100.0) }
    });
    let mut u1 = request(1, Selection::empty(), SelectionPaintMode::Add, 1.);
    u1.dabs[0].center = Point { x: 160., y: 200. };
    u1.dabs[0].radii = [10.; 2];
    u1.area = Some(area1.clone());
    assert!(self::paint(&mut r, &u1).unwrap());
    assert_eq!(r.selection_painter.as_ref().unwrap().active.as_ref().unwrap().pages.len(), 1);
    let first = screen_cov(&r, &mut presenter);
    assert_eq!(cov_at(&first, 0, 0), 255);
    assert_eq!(cov_at(&first, 280, 100), 255);
    assert_eq!(cov_at(&first, 160, 200), 255);
    assert_eq!(cov_at(&first, 390, 290), 0);
    let smooth_count = (230..250).filter(|&x| (1..255).contains(&cov_at(&first, x, 100))).count();
    assert!(smooth_count >= 1, "live area contour must have 1 px smooth antialiasing");

    let mut u2 = request(2, Selection::empty(), SelectionPaintMode::Add, 1.);
    u2.dabs[0].center = Point { x: 40., y: 40. };
    u2.dabs[0].radii = [10.; 2];
    u2.area = Some(area1);
    assert!(self::paint(&mut r, &u2).unwrap());
    let area2 = make_area([0, 0, 120, 120], 256, &|x, y| 30.0 - (x - 60.0).hypot(y - 60.0));
    u2.dabs.clear();
    u2.area = Some(area2);
    assert!(self::paint(&mut r, &u2).unwrap());
    let replaced = screen_cov(&r, &mut presenter);
    assert_eq!(cov_at(&replaced, 280, 100), 0, "replaced area must leave nothing behind on old pages");
    assert_eq!(cov_at(&replaced, 40, 40), 255, "painted dab stays selected");
    assert_eq!(cov_at(&replaced, 60, 60), 255, "new area is selected");

    let sub_area = make_area([240, 140, 160, 160], 256, &|x, y| if x >= 320. && y >= 220. { 6.0 } else { -6.0 });
    let mut u3 = request(3, Selection::full(), SelectionPaintMode::Subtract, 1.);
    u3.dabs.clear();
    u3.area = Some(sub_area);
    assert!(self::paint(&mut r, &u3).unwrap());
    let taken = screen_cov(&r, &mut presenter);
    assert_eq!(cov_at(&taken, 399, 299), 0, "subtract area reaches drawing border");
    assert_eq!(cov_at(&taken, 260, 160), 255, "negative cell stays selected");
    assert_eq!(cov_at(&taken, 10, 10), 255, "outside area stays selected");
}

#[test]
fn paint_area_settle_matches_edge_solve_on_stored_cases_and_respects_antialias() {
    const EDGE_CASES_BIN: &[u8] = include_bytes!("fixtures/snap_edge_cases.bin");
    let noise_val = |x: u32, y: u32, seed: u32| -> i32 {
        let h0 = x.wrapping_mul(374_761_393).wrapping_add(y.wrapping_mul(668_265_263)).wrapping_add(seed.wrapping_mul(1_442_695_041));
        let h1 = (h0 ^ (h0 >> 13)).wrapping_mul(1_274_126_177);
        ((h1 >> 24) % 25) as i32 - 12
    };
    let resize_area = |src: &[f32], sw: u32, sh: u32, dw: u32, dh: u32| -> Vec<f32> {
        let (sx, sy) = (f64::from(sw) / f64::from(dw), f64::from(sh) / f64::from(dh));
        let mut out = vec![0.0f32; (dw * dh) as usize];
        for dy in 0..dh {
            let (y0, y1) = (f64::from(dy) * sy, f64::from(dy + 1) * sy);
            for dx in 0..dw {
                let (x0, x1) = (f64::from(dx) * sx, f64::from(dx + 1) * sx);
                let (mut sum, mut wt) = (0.0, 0.0);
                for iy in y0.floor() as u32..(y1.ceil() as u32).min(sh) {
                    let wy = f64::from(iy + 1).min(y1) - f64::from(iy).max(y0);
                    for ix in x0.floor() as u32..(x1.ceil() as u32).min(sw) {
                        let w = ((f64::from(ix + 1).min(x1) - f64::from(ix).max(x0)) * wy).max(0.0);
                        sum += f64::from(src[(iy * sw + ix) as usize]) * w;
                        wt += w;
                    }
                }
                out[(dy * dw + dx) as usize] = (sum / wt.max(1e-9)) as f32;
            }
        }
        out
    };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let count = u32::from_le_bytes(EDGE_CASES_BIN[4..8].try_into().unwrap()) as usize;
    let mut off = 8usize;
    for idx in 0..count {
        let w = u32::from_le_bytes(EDGE_CASES_BIN[off..off + 4].try_into().unwrap());
        let h = u32::from_le_bytes(EDGE_CASES_BIN[off + 4..off + 8].try_into().unwrap());
        let bit_bytes = u32::from_le_bytes(EDGE_CASES_BIN[off + 8..off + 12].try_into().unwrap()) as usize;
        off += 12;
        let ref_res = &EDGE_CASES_BIN[off..off + bit_bytes];
        off += bit_bytes;
        let ref_band = &EDGE_CASES_BIN[off..off + bit_bytes];
        off += bit_bytes;

        let n = (w * h) as usize;
        let (mut rgb, mut guess, mut add, mut sub) = (Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n), Vec::with_capacity(n));
        for y in 0..h {
            let yf = y as f32;
            for x in 0..w {
                let xf = x as f32;
                let nv = noise_val(x, y, idx as u32);
                let (c, g, a, s) = match idx {
                    0 => {
                        let ang = (yf - 40.0).atan2(xf - 48.0);
                        let subj = (xf - 48.0).hypot(yf - 40.0) < 26.0 + 3.0 * (5.0 * ang).sin();
                        let base = if subj { [195, 125, 75] } else { [65, 110, 165] };
                        (base.map(|v| (v + nv).clamp(0, 255) as u8), ((24.0 - (xf - 51.0).hypot(yf - 38.0)) * 0.6).clamp(-6.0, 6.0), (xf - 48.0).hypot(yf - 40.0) <= 5.0, (xf - 12.0).hypot(yf - 12.0) <= 4.0)
                    }
                    1 => {
                        let subj = xf < 64.0 + 8.0 * (yf * 0.12).sin();
                        let base = if subj { [145, 130, 120] } else { [110, 125, 140] };
                        (base.map(|v| (v + nv.div_euclid(2)).clamp(0, 255) as u8), ((60.0 - xf) * 0.4).clamp(-6.0, 6.0), (xf - 64.0).hypot(yf - 48.0) <= 5.0, (xf - 68.0).hypot(yf - 24.0) <= 4.0)
                    }
                    2 => {
                        let subj = (52..59).contains(&x) && (52..59).contains(&y);
                        let base = if subj { [220, 210, 80] } else { [40, 45, 60] };
                        (base.map(|v| (v + nv).clamp(0, 255) as u8), ((4.0 - (xf - 55.0).hypot(yf - 55.0)) * 1.5).clamp(-6.0, 6.0), x == 55 && y == 55, false)
                    }
                    3 => {
                        let d = (xf - 30.0).hypot(yf - 25.0);
                        let subj = d < 42.0 && d > 14.0;
                        let c = if subj { [(180 + (x % 40)) as u8, (90 + (y % 50)) as u8, 110] } else { [70, 140, 120].map(|v| (v + nv).clamp(0, 255) as u8) };
                        (c, ((39.0 - d).min(d - 16.0) * 0.5).clamp(-6.0, 6.0), (xf - 55.0).hypot(yf - 25.0) <= 4.0, (xf - 30.0).hypot(yf - 25.0) <= 4.0)
                    }
                    4 => {
                        let subj = ((xf - 540.0) / 260.0).hypot((yf - 36.0) / 22.0) < 1.0 + 0.08 * (xf * 0.03).sin();
                        let base = if subj { [195, 125, 75] } else { [65, 110, 165] };
                        (base.map(|v| (v + nv).clamp(0, 255) as u8), ((1.0 - ((xf - 548.0) / 252.0).hypot((yf - 34.0) / 20.0)) * 8.0).clamp(-6.0, 6.0), (xf - 540.0).hypot(yf - 36.0) <= 8.0, (xf - 100.0).hypot(yf - 36.0) <= 8.0)
                    }
                    _ => {
                        let subj = xf > (24.0 + 6.0 * (yf * 0.025).sin()) && (180..960).contains(&y);
                        let base = if subj { [75, 175, 95] } else { [150, 70, 155] };
                        let dx = xf - 28.0;
                        let dy = (yf - 186.0).min(952.0 - yf);
                        (base.map(|v| (v + nv).clamp(0, 255) as u8), (dx.min(dy) * 0.4).clamp(-6.0, 6.0), (xf - 45.0).hypot(yf - 500.0) <= 6.0, (xf - 10.0).hypot(yf - 500.0) <= 6.0)
                    }
                };
                rgb.push(c);
                guess.push(g);
                add.push(a);
                sub.push(s);
            }
        }
        let (ox, oy, doc_w, doc_h) = if idx == 0 { (40u32, 30u32, w + 80, h + 60) } else { (0, 0, w, h) };
        let mut doc = paint_document([doc_w, doc_h], "edge case");
        placement::set_source(&mut doc, layer_core::color::source::rgba8_source([doc_w, doc_h], |x, y| {
            if x >= ox && x < ox + w && y >= oy && y < oy + h {
                let c = rgb[((y - oy) * w + (x - ox)) as usize];
                [c[0], c[1], c[2], 255]
            } else {
                [20, 20, 20, 255]
            }
        }));
        crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), [doc_w, doc_h]) });

        let side = (w.max(h).min(1024) * 4).next_multiple_of(16);
        let [vw, vh] = layer_render::small_shape(w, h, side / 4);
        let cells = if [vw, vh] == [w, h] { guess } else { resize_area(&guess, w, h, vw, vh) };
        let marks: Vec<u8> = if [vw, vh] == [w, h] {
            add.iter().zip(&sub).map(|(&a, &s)| u8::from(a) | (u8::from(s) << 1)).collect()
        } else {
            let af: Vec<f32> = add.iter().map(|&b| f32::from(b)).collect();
            let sf: Vec<f32> = sub.iter().map(|&b| f32::from(b)).collect();
            resize_area(&af, w, h, vw, vh)
                .into_iter()
                .zip(resize_area(&sf, w, h, vw, vh))
                .map(|(a, s)| u8::from(a > 0.5) | (u8::from(s > 0.5) << 1))
                .collect()
        };
        let area = Arc::new(layer_render::PaintArea {
            region: [ox, oy, w, h],
            side,
            cells: Arc::from(cells),
            settle: Some(layer_render::PaintSettle {
                source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
                marks: Arc::from(marks),
                antialias: idx != 0,
            }),
        });
        let mut update = request(10 + idx as u64, Selection::empty(), SelectionPaintMode::Add, 1.);
        update.dabs.clear();
        update.area = Some(area);
        update.finish = true;
        let sel = finish_with_settle(&mut r, &update);

        if idx == 0 {
            for y in 0..doc_h {
                for x in 0..doc_w {
                    let v = value(&sel, x, y);
                    assert!(v == 0 || v == 255, "hard edge without antialias must be binary, got {v} at ({x},{y})");
                    if x < ox || x >= ox + w || y < oy || y >= oy + h {
                        assert_eq!(v, 0, "pixels outside settle square must stay unselected");
                    }
                }
            }
        }
        let (mut band_total, mut band_diff, mut outside_diff) = (0usize, 0usize, 0usize);
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                let got = value(&sel, ox + x, oy + y) > 127;
                let exp = ((ref_res[i / 8] >> (i % 8)) & 1) != 0;
                let in_band = ((ref_band[i / 8] >> (i % 8)) & 1) != 0;
                if in_band {
                    band_total += 1;
                    if got != exp { band_diff += 1; }
                } else if got != exp {
                    outside_diff += 1;
                }
            }
        }
        let pct = 100.0 * band_diff as f64 / band_total.max(1) as f64;
        assert_eq!(outside_diff, 0, "settle case {idx}: outside band differed ({outside_diff})");
        assert!(pct <= 0.5, "settle case {idx}: band diff {pct:.3}% exceeds 0.5% ({band_diff}/{band_total})");
    }
}

#[test]
fn paint_area_192x192_live_and_settle_produces_exact_edge() {
    let extent = [1200u32, 1200];
    let mut doc = paint_document(extent, "192x192 settle");
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, y| {
        if (x as f32 - 600.0).hypot(y as f32 - 600.0) <= 320.0 {
            [235, 55, 45, 255]
        } else {
            [35, 50, 70, 255]
        }
    }));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });

    let (gw, gh) = (192usize, 192usize);
    let cell = 1200.0 / 192.0;
    let mut cells = vec![0.0f32; gw * gh];
    let mut marks = vec![0u8; gw * gh];
    for y in 0..gh {
        for x in 0..gw {
            let px = (x as f32 + 0.5) * cell;
            let py = (y as f32 + 0.5) * cell;
            let dist = 328.0 - (px - 600.0).hypot(py - 600.0);
            cells[y * gw + x] = (dist * 0.25).clamp(-6.0, 6.0);
            if (px - 600.0).hypot(py - 600.0) <= 120.0 {
                marks[y * gw + x] = 1;
            }
        }
    }
    let live_area = Arc::new(layer_render::PaintArea {
        region: [0, 0, 1200, 1200],
        side: 768,
        cells: Arc::from(cells.clone()),
        settle: None,
    });
    assert_eq!(live_area.grid(), [192, 192]);
    let mut live_req = request(90, Selection::empty(), SelectionPaintMode::Add, 1.);
    live_req.dabs.clear();
    live_req.area = Some(live_area);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !r.paint_selection(&live_req).unwrap() {
        assert!(std::time::Instant::now() < deadline, "live 192x192 paint timed out");
        r.compilation.drive();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let settle_area = Arc::new(layer_render::PaintArea {
        region: [0, 0, 1200, 1200],
        side: 768,
        cells: Arc::from(cells),
        settle: Some(layer_render::PaintSettle {
            source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
            marks: Arc::from(marks),
            antialias: true,
        }),
    });
    let mut settle_req = request(90, Selection::empty(), SelectionPaintMode::Add, 1.);
    settle_req.dabs.clear();
    settle_req.area = Some(settle_area);
    settle_req.finish = true;
    let sel = finish_with_settle(&mut r, &settle_req);

    assert_eq!(value(&sel, 600, 600), 255);
    assert_eq!(value(&sel, 880, 600), 255);
    assert_eq!(value(&sel, 926, 600), 0, "edge settle must snap inward from 328 px rough area to 320 px image edge");
    assert_eq!(value(&sel, 100, 100), 0);
}

#[test]
fn small_selection_paint_on_large_page_does_not_scale_with_page_size() {
    let extent = [4000u32, 4000];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "small").scene(), [128; 2]) },
    );
    r.document_extent = extent;

    let mut u1 = request(701, Selection::empty(), SelectionPaintMode::Add, 1.);
    u1.dabs[0].center = Point { x: 1080., y: 1080. };
    u1.dabs[0].radii = [40.; 2];
    assert!(self::paint(&mut r, &u1).unwrap());
    let live_bytes = r.selection_painter.as_ref().unwrap().storage_bytes();
    assert!(live_bytes < 2 << 20, "live 4000x4000 small stroke used {live_bytes} bytes");

    u1.dabs.clear();
    u1.finish = true;
    assert!(self::paint(&mut r, &u1).unwrap());
    let finish_bytes = r.selection_painter.as_ref().unwrap().storage_bytes();
    assert!(finish_bytes < 2 << 20, "finish capture on 4000x4000 used {finish_bytes} bytes");
    let first = Selection::pixels(
        crate::test_support::wait_until("first capture timed out", || r.take_selection_paint().ok_or(()))
            .unwrap()
            .pixels,
    );
    assert_eq!(value(&first, 1080, 1080), 255);
    assert_eq!(value(&first, 100, 100), 0);

    let mut u2 = request(702, first, SelectionPaintMode::Add, 1.);
    u2.dabs[0].center = Point { x: 3200., y: 3200. };
    u2.dabs[0].radii = [40.; 2];
    u2.finish = true;
    assert!(self::paint(&mut r, &u2).unwrap());
    let second_bytes = r.selection_painter.as_ref().unwrap().storage_bytes();
    assert!(second_bytes < 3 << 20, "second stroke across corners used {second_bytes} bytes");
    let second = Selection::pixels(
        crate::test_support::wait_until("second capture timed out", || r.take_selection_paint().ok_or(()))
            .unwrap()
            .pixels,
    );
    assert_eq!(value(&second, 1080, 1080), 255);
    assert_eq!(value(&second, 3200, 3200), 255);
    assert_eq!(value(&second, 2000, 2000), 0);

    let mut u3 = request(703, Selection::full(), SelectionPaintMode::Subtract, 1.);
    u3.dabs[0].center = Point { x: 1080., y: 1080. };
    u3.dabs[0].radii = [40.; 2];
    u3.finish = true;
    assert!(self::paint(&mut r, &u3).unwrap());
    let full_sub_bytes = r.selection_painter.as_ref().unwrap().storage_bytes();
    assert!(full_sub_bytes < 2 << 20, "subtract from full on 4000x4000 used {full_sub_bytes} bytes");
    let full_sub = Selection::pixels(
        crate::test_support::wait_until("full sub capture timed out", || r.take_selection_paint().ok_or(()))
            .unwrap()
            .pixels,
    );
    assert_eq!(value(&full_sub, 1080, 1080), 0);
    assert_eq!(value(&full_sub, 100, 100), 255);
    assert_eq!(value(&full_sub, 3999, 3999), 255);
}

#[test]
fn settle_without_antialias_thresholds_combined_coverage_and_preserves_soft_base() {
    let extent = [256u32, 256];
    let doc = paint_document(extent, "hard settle");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let make_area = || {
        Arc::new(layer_render::PaintArea {
            region: [0, 0, extent[0], extent[1]],
            side: 256,
            cells: Arc::from(vec![-6.0f32; 64 * 64]),
            settle: Some(layer_render::PaintSettle {
                source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
                marks: Arc::from(vec![0u8; 64 * 64]),
                antialias: false,
            }),
        })
    };
    let make_dab = || {
        let mut d = dab([1.; 4]);
        d.center = Point { x: 100.0, y: 100.5 };
        d.radii = [12.0; 2];
        d.flow = 1.0;
        d.hardness = 1.0;
        d
    };

    let mut req_empty = request(801, Selection::empty(), SelectionPaintMode::Add, 1.0);
    req_empty.dabs = vec![make_dab()];
    req_empty.area = Some(make_area());
    req_empty.finish = true;
    let sel_empty = finish_with_settle(&mut r, &req_empty);
    assert_eq!(value(&sel_empty, 100, 100), 255);
    let rim = value(&sel_empty, 111, 100);
    assert!(rim == 0 || rim == 255, "hard settle at (111,100) must be binary, got {rim}");
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let v = value(&sel_empty, x, y);
            assert!(v == 0 || v == 255, "empty hard settle must be binary, got {v} at ({x},{y})");
        }
    }

    let mut req_live = request(802, Selection::empty(), SelectionPaintMode::Add, 1.0);
    req_live.dabs = vec![make_dab()];
    assert!(self::paint(&mut r, &req_live).unwrap());
    req_live.dabs.clear();
    req_live.area = Some(make_area());
    req_live.finish = true;
    let sel_two_step = finish_with_settle(&mut r, &req_live);
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let v = value(&sel_two_step, x, y);
            assert!(v == 0 || v == 255, "two-step hard settle must be binary, got {v} at ({x},{y})");
        }
    }

    let soft_pixels = layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], vec![0x6464_6464; (extent[0] / 4 * extent[1]) as usize]).unwrap();
    let soft_base = Selection::pixels(Arc::new(soft_pixels));

    let mut req_add = request(803, soft_base.clone(), SelectionPaintMode::Add, 1.0);
    req_add.dabs = vec![make_dab()];
    req_add.area = Some(make_area());
    req_add.finish = true;
    let sel_add = finish_with_settle(&mut r, &req_add);
    assert_eq!(value(&sel_add, 100, 100), 255);
    assert_eq!(value(&sel_add, 10, 10), 100);
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let v = value(&sel_add, x, y);
            assert!(v == 100 || v == 255, "hard Add on soft base must yield only 100 or 255, got {v} at ({x},{y})");
        }
    }

    let mut req_sub = request(804, soft_base, SelectionPaintMode::Subtract, 1.0);
    req_sub.dabs = vec![make_dab()];
    req_sub.area = Some(make_area());
    req_sub.finish = true;
    let sel_sub = finish_with_settle(&mut r, &req_sub);
    assert_eq!(value(&sel_sub, 100, 100), 0);
    assert_eq!(value(&sel_sub, 10, 10), 100);
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let v = value(&sel_sub, x, y);
            assert!(v == 0 || v == 100, "hard Subtract on soft base must yield only 0 or 100, got {v} at ({x},{y})");
        }
    }
}

#[test]
fn small_dab_over_edge_rectangle_and_far_marks_stays_bounded() {
    let extent = [4000u32, 4000];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "small").scene(), [128; 2]) },
    );
    r.document_extent = extent;

    let rect = Selection::polygon(vec![
        Point { x: 2., y: 2. },
        Point { x: 3998., y: 2. },
        Point { x: 3998., y: 3998. },
        Point { x: 2., y: 3998. },
    ])
    .unwrap();
    let mut req = request(901, rect, SelectionPaintMode::Subtract, 1.);
    req.dabs[0].center = Point { x: 1080., y: 1080. };
    req.dabs[0].radii = [40.; 2];
    req.finish = true;
    assert!(self::paint(&mut r, &req).unwrap());
    let reply = crate::test_support::wait_until("rect capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(reply.changed);
    let first_resident = reply.pixels.resident_bytes();
    let sel = Selection::pixels(reply.pixels);
    assert_eq!(value(&sel, 1080, 1080), 0);
    assert_eq!(value(&sel, 100, 100), 255);
    assert_eq!(value(&sel, 3997, 3997), 255);
    assert_eq!(value(&sel, 0, 0), 0);
    assert_eq!(value(&sel, 3999, 3999), 0);

    let mut second = request(902, sel, SelectionPaintMode::Subtract, 1.);
    second.dabs[0].center = Point { x: 2160., y: 2160. };
    second.dabs[0].radii = [40.; 2];
    second.finish = true;
    assert!(self::paint(&mut r, &second).unwrap());
    let finish_bytes = r.selection_painter.as_ref().unwrap().storage_bytes();
    assert!(finish_bytes < 2 << 20, "second subtract dab over resolved rectangle used {finish_bytes} bytes");
    let reply2 = crate::test_support::wait_until("rect second capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(reply2.changed);
    assert_eq!(reply2.pixels.resident_bytes() - first_resident, layer_core::SELECTION_PAGE_WORDS * 4);
    let sel2 = Selection::pixels(reply2.pixels);
    assert_eq!(value(&sel2, 1080, 1080), 0);
    assert_eq!(value(&sel2, 2160, 2160), 0);
    assert_eq!(value(&sel2, 100, 100), 255);
}

#[test]
fn unchanged_touched_page_preserves_earlier_owner() {
    let extent = [512u32, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document(extent, "owners").scene(), extent) },
    );
    let mut u1 = request(911, Selection::empty(), SelectionPaintMode::Add, 1.);
    u1.dabs = vec![
        Dab { center: Point { x: 64., y: 64. }, radii: [24.; 2], flow: 1., hardness: 1., ..dab([1.; 4]) },
        Dab { center: Point { x: 320., y: 64. }, radii: [24.; 2], flow: 1., hardness: 1., ..dab([1.; 4]) },
    ];
    u1.finish = true;
    assert!(self::paint(&mut r, &u1).unwrap());
    let first = crate::test_support::wait_until("first capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    let (_, first_pages) = first.pixels.paged_parts().unwrap();
    let page0_ptr = Arc::as_ptr(&first_pages[&[0, 0]].0);

    let mut u2 = request(912, Selection::pixels(first.pixels.clone()), SelectionPaintMode::Add, 1.);
    u2.dabs = vec![
        Dab { center: Point { x: 64., y: 64. }, radii: [8.; 2], flow: 1., hardness: 1., ..dab([1.; 4]) },
        Dab { center: Point { x: 400., y: 180. }, radii: [16.; 2], flow: 1., hardness: 1., ..dab([1.; 4]) },
    ];
    u2.finish = true;
    assert!(self::paint(&mut r, &u2).unwrap());
    let second = crate::test_support::wait_until("second capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(second.changed);
    let (_, second_pages) = second.pixels.paged_parts().unwrap();
    assert_eq!(Arc::as_ptr(&second_pages[&[0, 0]].0), page0_ptr, "unchanged page [0,0] must keep its earlier Arc owner");
}

#[test]
fn erased_pages_recycle_slots_on_512k_renderer() {
    let mut r = limited_renderer(512 << 10);
    r.document_extent = [1024, 1024];
    let mut u = request(920, Selection::empty(), SelectionPaintMode::Add, 1.);
    u.dabs[0].center = Point { x: 128., y: 128. };
    u.dabs[0].radii = [16.; 2];
    u.dabs[0].hardness = 1.;
    u.finish = true;
    assert!(self::paint(&mut r, &u).unwrap());
    let mut current = Selection::pixels(
        crate::test_support::wait_until("base mark timed out", || r.take_selection_paint().ok_or(()))
            .unwrap()
            .pixels,
    );

    let mut id = 921u64;
    for [px, py] in [[1, 0], [2, 0], [3, 0], [0, 1], [1, 1], [2, 1]] {
        let center = Point { x: px as f32 * 256. + 128., y: py as f32 * 256. + 128. };
        let mut add = request(id, current.clone(), SelectionPaintMode::Add, 1.);
        add.dabs[0].center = center;
        add.dabs[0].radii = [16.; 2];
        add.dabs[0].hardness = 1.;
        add.finish = true;
        id += 1;
        assert!(self::paint(&mut r, &add).unwrap(), "add on page [{px},{py}] failed");
        current = Selection::pixels(
            crate::test_support::wait_until("add timed out", || r.take_selection_paint().ok_or(()))
                .unwrap()
                .pixels,
        );

        let mut erase = request(id, current.clone(), SelectionPaintMode::Subtract, 1.);
        erase.dabs[0].center = center;
        erase.dabs[0].radii = [32.; 2];
        erase.dabs[0].hardness = 1.;
        erase.finish = true;
        id += 1;
        assert!(self::paint(&mut r, &erase).unwrap(), "erase on page [{px},{py}] failed");
        current = Selection::pixels(
            crate::test_support::wait_until("erase timed out", || r.take_selection_paint().ok_or(()))
                .unwrap()
                .pixels,
        );
    }

    let mut eighth = request(id, current, SelectionPaintMode::Add, 1.);
    eighth.dabs[0].center = Point { x: 3. * 256. + 128., y: 256. + 128. };
    eighth.dabs[0].radii = [16.; 2];
    eighth.dabs[0].hardness = 1.;
    eighth.finish = true;
    assert!(self::paint(&mut r, &eighth).unwrap(), "8th page must fit after earlier erased pages recycled");
    let final_sel = Selection::pixels(
        crate::test_support::wait_until("8th capture timed out", || r.take_selection_paint().ok_or(()))
            .unwrap()
            .pixels,
    );
    assert_eq!(value(&final_sel, 128, 128), 255);
    assert_eq!(value(&final_sel, 3 * 256 + 128, 256 + 128), 255);
}

#[test]
fn flat_byte_base_with_shadowed_paged_edits_fits_512k_outline_check() {
    let mut r = limited_renderer(512 << 10);
    let extent = [768u32, 512];
    r.document_extent = extent;
    let flat_words = vec![u32::MAX; (extent[0] / 4 * extent[1]) as usize];
    let flat = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], flat_words).unwrap(),
    ));
    let mut sub = request(931, flat, SelectionPaintMode::Subtract, 1.);
    sub.dabs[0].center = Point { x: 256., y: 100. };
    sub.dabs[0].radii = [20.; 2];
    sub.dabs[0].hardness = 1.;
    sub.finish = true;
    assert!(self::paint(&mut r, &sub).unwrap());
    let sel = Selection::pixels(
        crate::test_support::wait_until("shadowed capture timed out", || r.take_selection_paint().ok_or(()))
            .unwrap()
            .pixels,
    );
    r.set_selection_outline(Some(&sel)).expect("six-page union fits under 512 KiB outline limit");
    assert_eq!(value(&sel, 256, 100), 0);
    assert_eq!(value(&sel, 700, 400), 255);
}

#[test]
fn all_wgsl_selection_readers_use_shared_addressing() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![root.clone()];
    let mut readers_using_shared = std::collections::BTreeSet::new();
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("wgsl") {
                continue;
            }
            let rel = path.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
            let src = std::fs::read_to_string(&path).unwrap();
            if rel != "selection_clip.wgsl" && rel != "selection_paint.wgsl" {
                assert!(
                    !src.contains("* 16384u") && !src.contains("*16384u"),
                    "{rel} hand-rolls paged selection stride instead of using selection_clip.wgsl"
                );
            }
            if rel != "selection_clip.wgsl" {
                assert!(
                    !src.contains("select(15u,255u,bytes)")
                        && !src.contains("select(15u, 255u, bytes)")
                        && !src.contains("info.y >= 3u")
                        && !src.contains("info.y>=3u")
                        && !src.contains("second[base+5u]==2u"),
                    "{rel} hand-rolls selection packing instead of using selection_clip.wgsl"
                );
                if src.contains("selection_word_index(") {
                    readers_using_shared.insert(rel);
                }
            }
        }
    }
    let audited: std::collections::BTreeSet<String> = [
        "object_network/snap_rw.wgsl",
        "present.wgsl",
        "refine_edge/pages.wgsl",
        "region_lines.wgsl",
        "selection_refine.wgsl",
        "selection_resample.wgsl",
        "snapshot/statistics.wgsl",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(readers_using_shared, audited, "update the flat-vs-paged reader equivalence suite when adding a new WGSL selection reader");
}

fn with_poll_held<T>(r: &mut WgpuRasterizer, run: impl FnOnce(&mut WgpuRasterizer) -> T) -> T {
    let (entered, ready) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    r.device.retirement_handle().run(move || {
        let _ = entered.send(());
        let _ = held.recv();
    });
    ready.recv_timeout(crate::READBACK_TIMEOUT).unwrap();
    let result = run(r);
    drop(release);
    result
}

#[test]
fn four_case_4000x4000_dab_measurements_and_budget_accounting() {
    let extent = [4000u32, 4000];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "measure").scene(), [128; 2]) },
    );
    r.document_extent = extent;
    pollster::block_on(
        r.compilation.prepare_all(r.recipes.selection_paint.pipelines.iter().chain(r.selection_clip.pipelines())),
    )
    .unwrap();

    let rect = Selection::polygon(vec![
        Point { x: 2., y: 2. },
        Point { x: 3998., y: 2. },
        Point { x: 3998., y: 3998. },
        Point { x: 2., y: 3998. },
    ])
    .unwrap();

    let mut mark_page = vec![0u32; layer_core::SELECTION_PAGE_WORDS];
    for y in 40..88u32 {
        for x in 40..88u32 {
            mark_page[(y * 64 + x / 4) as usize] |= 0xffu32 << ((x % 4) * 8);
        }
    }
    let mark_arc: Arc<[u32]> = mark_page.into();
    let two_marks = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::from_pages(
            extent,
            layer_core::SelectionPageBase::Uniform(0),
            layer_core::SelectionPages::from([
                ([0, 0], (mark_arc.clone(), [40, 40, 88, 88])),
                ([15, 15], (mark_arc, [3880, 3880, 3928, 3928])),
            ]),
        )
        .unwrap(),
    ));

    let cases: [(&str, Selection, SelectionPaintMode); 4] = [
        ("empty", Selection::empty(), SelectionPaintMode::Add),
        ("select_all", Selection::full(), SelectionPaintMode::Subtract),
        ("edge_rectangle", rect, SelectionPaintMode::Subtract),
        ("two_far_marks", two_marks, SelectionPaintMode::Add),
    ];

    for (idx, (label, before, mode)) in cases.into_iter().enumerate() {
        crate::test_support::complete(&r);
        let idle = r.raster_tiers.paint.used() - r.selection_clip.storage_bytes();
        let mut req = request(950 + idx as u64, before, mode, 1.);
        req.dabs[0].center = Point { x: 1080., y: 1080. };
        req.dabs[0].radii = [40.; 2];
        req.finish = true;
        let (tier_used, clip_bytes, before_bytes, output_bytes, readback_bytes, in_flight_bytes, total_bytes) =
            with_poll_held(&mut r, |r| {
                assert!(r.paint_selection(&req).unwrap());
                let painter = r.selection_painter.as_ref().unwrap();
                let active = painter.active.as_ref().unwrap();
                (
                    r.raster_tiers.paint.used() - idle,
                    r.selection_clip.storage_bytes(),
                    active.before_pages_bytes(),
                    active.output_bytes(),
                    painter.pending_readback_bytes(),
                    painter.in_flight_temporary_bytes(),
                    painter.storage_bytes(),
                )
            });
        assert_eq!(
            tier_used,
            total_bytes + clip_bytes,
            "{label}: tier accounting must match owned + in-flight temporary storage without double counting"
        );
        if label == "edge_rectangle" {
            assert_eq!(readback_bytes, 65_600 + 16_000_000, "{label}: first stroke resolves base once alongside 1 page");
        } else {
            assert_eq!(readback_bytes, 65_600, "{label}: readback must be exactly 1 page");
            assert!(before_bytes <= 80 << 10, "{label}: before clip must stay bounded, got {before_bytes}");
        }
        assert!(in_flight_bytes >= 65_600, "{label}: capture work buffer must be counted in flight");
        assert!(output_bytes < 128 << 10, "{label}: output must be 1 page, got {output_bytes}");
        let reply = crate::test_support::wait_until("4000 capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
        assert!(reply.changed);
        if label == "edge_rectangle" {
            let resolved_resident = reply.pixels.resident_bytes();
            crate::test_support::complete(&r);
            let idle2 = r.raster_tiers.paint.used() - r.selection_clip.storage_bytes();
            let mut req2 = request(959, Selection::pixels(reply.pixels), mode, 1.);
            req2.dabs[0].center = Point { x: 2160., y: 2160. };
            req2.dabs[0].radii = [40.; 2];
            req2.finish = true;
            let (tier_used2, clip_bytes2, total_bytes2, readback_bytes2, output_bytes2) =
                with_poll_held(&mut r, |r| {
                    assert!(r.paint_selection(&req2).unwrap());
                    let painter2 = r.selection_painter.as_ref().unwrap();
                    (
                        r.raster_tiers.paint.used() - idle2,
                        r.selection_clip.storage_bytes(),
                        painter2.storage_bytes(),
                        painter2.pending_readback_bytes(),
                        painter2.active.as_ref().unwrap().output_bytes(),
                    )
                });
            assert_eq!(
                tier_used2,
                total_bytes2 + clip_bytes2,
                "{label} second stroke: tier accounting must match"
            );
            assert_eq!(readback_bytes2, 65_600, "{label} second stroke readback must be 1 page");
            assert!(output_bytes2 < 128 << 10);
            let reply2 = crate::test_support::wait_until("4000 second capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
            assert!(reply2.changed);
            assert_eq!(reply2.pixels.resident_bytes() - resolved_resident, layer_core::SELECTION_PAGE_WORDS * 4);
        } else {
            assert!(reply.pixels.resident_bytes() <= 3 * 65_536, "{label}: retained bytes {}", reply.pixels.resident_bytes());
        }
    }

    crate::test_support::complete(&r);
    let idle = r.raster_tiers.paint.used() - r.selection_clip.storage_bytes();
    let mut grow = request(960, Selection::empty(), SelectionPaintMode::Add, 1.);
    grow.dabs = vec![
        Dab { center: Point { x: 100., y: 100. }, radii: [20.; 2], ..dab([1.; 4]) },
        Dab { center: Point { x: 400., y: 100. }, radii: [20.; 2], ..dab([1.; 4]) },
    ];
    let (in_flight, tier_used, expected_bytes) = with_poll_held(&mut r, |r| {
        assert!(r.paint_selection(&grow).unwrap());
        let painter = r.selection_painter.as_ref().unwrap();
        (
            painter.in_flight_temporary_bytes(),
            r.raster_tiers.paint.used() - idle,
            painter.storage_bytes() + r.selection_clip.storage_bytes(),
        )
    });
    assert!(
        in_flight > 0,
        "superseded growth buffers must be charged while in flight"
    );
    assert_eq!(
        tier_used,
        expected_bytes,
        "growth in-flight charge must match tier"
    );
    crate::test_support::complete(&r);
    let painter = r.selection_painter.as_ref().unwrap();
    assert_eq!(
        painter.in_flight_temporary_bytes(),
        0,
        "superseded growth charge must release once GPU work completes"
    );
    assert_eq!(
        r.raster_tiers.paint.used() - idle,
        painter.storage_bytes() + r.selection_clip.storage_bytes(),
        "tier accounting must still match after growth retirement completes"
    );
    r.cancel_selection_paint();
}

#[test]
fn all_gpu_selection_readers_match_flat_and_paged_both_defaults() {
    let extent = [768u32, 256];
    let mut flat_words = vec![0u32; (extent[0] / 4 * extent[1]) as usize];
    let mut page1 = vec![0u32; layer_core::SELECTION_PAGE_WORDS];
    for y in 40..120u32 {
        for x in 290..380u32 {
            let v = if x < 330 { 255u32 } else { 180u32 };
            flat_words[(y * (extent[0] / 4) + x / 4) as usize] |= v << ((x % 4) * 8);
            let lx = x - 256;
            page1[(y * 64 + lx / 4) as usize] |= v << ((lx % 4) * 8);
        }
    }
    for y in 0..extent[1] {
        for x in 512..768u32 {
            flat_words[(y * (extent[0] / 4) + x / 4) as usize] |= 0xffu32 << ((x % 4) * 8);
        }
    }
    let page1_arc: Arc<[u32]> = page1.into();
    let zero_page: Arc<[u32]> = vec![0u32; layer_core::SELECTION_PAGE_WORDS].into();
    let full_page: Arc<[u32]> = vec![u32::MAX; layer_core::SELECTION_PAGE_WORDS].into();
    let flat_sel = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::bytes(extent, [290, 0, 768, 256], flat_words).unwrap(),
    ));
    let paged_zero = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::from_pages(
            extent,
            layer_core::SelectionPageBase::Uniform(0),
            layer_core::SelectionPages::from([
                ([1, 0], (page1_arc.clone(), [290, 40, 380, 120])),
                ([2, 0], (full_page, [512, 0, 768, 256])),
            ]),
        )
        .unwrap(),
    ));
    let paged_full = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::from_pages(
            extent,
            layer_core::SelectionPageBase::Uniform(255),
            layer_core::SelectionPages::from([
                ([0, 0], (zero_page, [0; 4])),
                ([1, 0], (page1_arc, [290, 40, 380, 120])),
            ]),
        )
        .unwrap(),
    ));
    assert_eq!(flat_sel, paged_zero);
    assert_eq!(flat_sel, paged_full);
    let variants = [flat_sel, paged_zero, paged_full];

    let mut stat_doc = paint_document(extent, "readers");
    placement::set_source(
        &mut stat_doc,
        layer_core::color::source::rgba8_source(extent, |x, y| [(x & 255) as u8, (y & 255) as u8, 120, 255]),
    );
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(stat_doc.scene(), extent) },
    );

    let clip_results: Vec<Vec<u32>> = variants
        .iter()
        .map(|sel| {
            r.selection_clip.reset();
            let req = layer_render::RegionRequest {
                request_id: 1001,
                source: layer_render::RegionSource::Scene {
                    snapshot: stat_doc.snapshot(),
                    scope: SceneScope::Raw(target(&stat_doc)),
                },
                contiguous: false,
                position: [600, 100],
                tolerance: 1.0,
                refinement: Default::default(),
                limit: Some(Arc::new(sel.clone())),
                enclosure: None,
                selection: None,
                trail: None,
                fill_areas: None,
                colour_mode: Default::default(),
                fill: None,
                reference_count: None,
                paper: None,
            };
            crate::test_support::receive_request(&mut r, req).pixels.words().to_vec()
        })
        .collect();
    assert_eq!(clip_results[1], clip_results[0], "selection_clip.wgsl format 3 != flat");
    assert_eq!(clip_results[2], clip_results[0], "selection_clip.wgsl format 4 != flat");

    let target_tex = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "present reader").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let present_results: Vec<Vec<u8>> = variants
        .iter()
        .map(|sel| {
            r.selection_clip.reset();
            r.set_selection_outline(Some(sel)).unwrap();
            pollster::block_on(presenter.prepare(&r)).unwrap();
            presenter
                .present(&r, &target_tex.create_view(&Default::default()), crate::test_support::view(extent), [1.; 4])
                .unwrap();
            page_bytes(&r, &target_tex)
        })
        .collect();
    assert_eq!(present_results[1], present_results[0], "present.wgsl format 3 != flat");
    assert_eq!(present_results[2], present_results[0], "present.wgsl format 4 != flat");
    r.set_selection_overlay(None);
    r.set_selection_outline(None).unwrap();

    let rotated_affine = layer_core::Affine([0.96, 0.28, -0.28, 0.96, 12.0, -4.0]);
    let resample_results: Vec<Vec<u32>> = variants
        .iter()
        .map(|sel| {
            r.selection_clip.reset();
            let transformed = sel.transformed(rotated_affine).unwrap();
            let req = layer_render::RegionRequest {
                request_id: 1002,
                source: layer_render::RegionSource::Selection(Arc::new(transformed)),
                contiguous: false,
                position: [0, 0],
                tolerance: 0.,
                refinement: Default::default(),
                limit: None,
                enclosure: None,
                selection: Some(layer_render::SelectionRefinement {
                    resize: 0,
                    mode: layer_core::SelectionMode::New,
                    antialias: true,
                    feather: 0.,
                    previous: None,
                    source_to_document: layer_core::Affine::IDENTITY,
                    keep_canvas_edges: false,
                }),
                trail: None,
                fill_areas: None,
                colour_mode: Default::default(),
                fill: None,
                reference_count: None,
                paper: None,
            };
            crate::test_support::receive_request(&mut r, req).pixels.words().to_vec()
        })
        .collect();
    assert_eq!(resample_results[1], resample_results[0], "selection_resample.wgsl format 3 != flat");
    assert_eq!(resample_results[2], resample_results[0], "selection_resample.wgsl format 4 != flat");

    let refine_results: Vec<Vec<u32>> = variants
        .iter()
        .map(|sel| {
            r.selection_clip.reset();
            let req = layer_render::RegionRequest {
                request_id: 1003,
                source: layer_render::RegionSource::Selection(Arc::new(sel.clone())),
                contiguous: false,
                position: [0, 0],
                tolerance: 0.,
                refinement: Default::default(),
                limit: None,
                enclosure: None,
                selection: Some(layer_render::SelectionRefinement {
                    resize: 0,
                    mode: layer_core::SelectionMode::Add,
                    antialias: true,
                    feather: 2.,
                    previous: Some(Arc::new(sel.clone())),
                    source_to_document: layer_core::Affine::IDENTITY,
                    keep_canvas_edges: false,
                }),
                trail: None,
                fill_areas: None,
                colour_mode: Default::default(),
                fill: None,
                reference_count: None,
                paper: None,
            };
            crate::test_support::receive_request(&mut r, req).pixels.words().to_vec()
        })
        .collect();
    assert_eq!(refine_results[1], refine_results[0], "selection_refine.wgsl format 3 != flat");
    assert_eq!(refine_results[2], refine_results[0], "selection_refine.wgsl format 4 != flat");

    let snap_gpu = r.snapshot_gpu();
    let stats_results: Vec<u64> = variants
        .iter()
        .map(|sel| {
            let mut doc = stat_doc.clone();
            doc.working.selection = Some(sel.clone());
            let hist = pollster::block_on(snap_gpu.artwork_statistics(
                layer_core::ArtworkStatisticsRequest {
                    query: layer_core::ArtworkQuery::new(&doc, layer_core::ArtworkSource::Visible),
                    selection: true,
                    preview: false,
                    waveform: false,
                },
                Default::default(),
            ))
            .unwrap();
            hist.pixels
        })
        .collect();
    assert!(stats_results[0] > 0);
    assert_eq!(stats_results[1], stats_results[0], "statistics.wgsl format 3 != flat");
    assert_eq!(stats_results[2], stats_results[0], "statistics.wgsl format 4 != flat");

    let refine_edge_results: Vec<Vec<u32>> = variants
        .iter()
        .map(|sel| {
            r.selection_clip.reset();
            let req = layer_render::RefineEdgeRequest {
                request_id: 1004,
                source: layer_render::RegionSource::Source(target(&stat_doc)),
                opening: Arc::new(sel.clone()),
                open: Arc::new(sel.clone()),
                colors: false,
            };
            assert!(r.request_region(layer_render::RegionTask::RefineEdge(Box::new(req))).unwrap());
            loop {
                let out = crate::test_support::wait_until("refine edge timed out", || r.take_region().ok_or(())).unwrap();
                let layer_render::RegionOutput::RefineEdge(res) = out else { panic!("expected refine edge"); };
                if res.finished {
                    return res.pixels.words().to_vec();
                }
            }
        })
        .collect();
    assert_eq!(refine_edge_results[1], refine_edge_results[0], "refine_edge/pages.wgsl format 3 != flat");
    assert_eq!(refine_edge_results[2], refine_edge_results[0], "refine_edge/pages.wgsl format 4 != flat");

    let snap_results: Vec<Vec<f32>> = variants
        .iter()
        .map(|sel| {
            r.selection_clip.reset();
            r.test_snap_previous_grid(extent, sel)
        })
        .collect();
    assert_eq!(snap_results[1], snap_results[0], "snap_rw.wgsl format 3 != flat");
    assert_eq!(snap_results[2], snap_results[0], "snap_rw.wgsl format 4 != flat");
}

#[test]
fn dab_over_rotated_and_inverted_painted_selections_matches_flat_and_never_nests() {
    use layer_core::SelectionShape;
    let extent = [512u32, 256];
    let doc = paint_document(extent, "rotate invert");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );

    let mut u0 = request(1101, Selection::empty(), SelectionPaintMode::Add, 1.);
    u0.dabs[0].center = Point { x: 100., y: 100. };
    u0.dabs[0].radii = [32.; 2];
    let first = submit_and_receive(&mut r, u0);

    let angle = 10f32.to_radians();
    let (cos, sin) = (angle.cos(), angle.sin());
    let cx = 160.0f32;
    let cy = 128.0f32;
    let rot = layer_core::Affine([
        cos,
        sin,
        -sin,
        cos,
        cx - cos * cx + sin * cy,
        cy - sin * cx - cos * cy,
    ]);

    let rotated_paged = first.transformed(rot).unwrap();
    let SelectionShape::Pixels(first_px) = &first.shape else { panic!("expected pixels"); };
    let first_flat = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::bytes(extent, first_px.bounds(), Arc::<[u32]>::from(first_px.words().to_vec())).unwrap(),
    ));
    let rotated_flat = first_flat.transformed(rot).unwrap();

    let mut req_paged = request(1102, rotated_paged, SelectionPaintMode::Add, 1.);
    req_paged.dabs[0].center = Point { x: 380., y: 150. };
    req_paged.dabs[0].radii = [20.; 2];
    let out_paged = submit_and_receive(&mut r, req_paged);

    let mut req_flat = request(1103, rotated_flat, SelectionPaintMode::Add, 1.);
    req_flat.dabs[0].center = Point { x: 380., y: 150. };
    req_flat.dabs[0].radii = [20.; 2];
    let out_flat = submit_and_receive(&mut r, req_flat);

    let SelectionShape::Pixels(out_px) = &out_paged.shape else { panic!("expected pixels"); };
    assert!(matches!(out_px.paged_parts().unwrap().0, layer_core::SelectionPageBase::Flat(p) if !p.is_paged()));
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            assert_eq!(value(&out_paged, x, y), value(&out_flat, x, y), "rotated painted mismatch at ({x},{y})");
        }
    }

    let mut current = out_paged;
    for step in 0..4u64 {
        let rotated = current.transformed(rot).unwrap();
        let mut req = request(1110 + step, rotated, SelectionPaintMode::Add, 1.);
        req.dabs[0].center = Point { x: 300. + step as f32 * 25., y: 90. };
        req.dabs[0].radii = [12.; 2];
        current = submit_and_receive(&mut r, req);
        let SelectionShape::Pixels(px) = &current.shape else { panic!("expected pixels"); };
        assert!(matches!(px.paged_parts().unwrap().0, layer_core::SelectionPageBase::Flat(p) if !p.is_paged()));
    }

    let mut inv_cur = first;
    let mut inv_ref = first_flat;
    for step in 0..5u64 {
        let inverted = Selection { inverted: !inv_cur.inverted, ..inv_cur };
        let inverted_ref = Selection { inverted: !inv_ref.inverted, ..inv_ref };
        let mode = if step % 2 == 0 { SelectionPaintMode::Subtract } else { SelectionPaintMode::Add };
        let mut req = request(1120 + step * 2, inverted, mode, 1.);
        req.dabs[0].center = Point { x: 310. + step as f32 * 25., y: 180. };
        req.dabs[0].radii = [10.; 2];
        let mut req_ref = req.clone();
        req_ref.id += 1;
        req_ref.before = Arc::new(inverted_ref);
        inv_cur = submit_and_receive(&mut r, req);
        inv_ref = submit_and_receive(&mut r, req_ref);
        let SelectionShape::Pixels(px) = &inv_cur.shape else { panic!("expected pixels"); };
        assert!(matches!(px.paged_parts().unwrap().0, layer_core::SelectionPageBase::Uniform(_)));
        for y in 0..extent[1] {
            for x in 0..extent[0] {
                assert_eq!(value(&inv_cur, x, y), value(&inv_ref, x, y), "inversion step {step} mismatch at ({x},{y})");
            }
        }
    }
}

#[test]
fn queued_selection_stroke_shows_prior_stroke_through_handoff_and_cancel() {
    let extent = [512u32, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "handoff");
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "handoff target").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let view = crate::test_support::view(extent);
    let sample_at = |r: &WgpuRasterizer, presenter: &mut crate::ViewportPresenter| -> ([u8; 4], [u8; 4], [u8; 4]) {
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        let bytes = page_bytes(r, &target);
        let at = |x: u32, y: u32| -> [u8; 4] {
            let o = ((y * extent[0] + x) * 4) as usize;
            bytes[o..o + 4].try_into().unwrap()
        };
        (at(100, 100), at(400, 100), at(256, 200))
    };
    let tinted = |px: [u8; 4]| px[0] > px[1].saturating_add(15);
    let untinted = |px: [u8; 4]| px[0] == px[1] && px[1] == px[2];

    let mut stroke_a = request(1201, Selection::empty(), SelectionPaintMode::Add, 1.);
    stroke_a.dabs[0].center = Point { x: 100., y: 100. };
    stroke_a.dabs[0].radii = [16.; 2];
    stroke_a.finish = true;
    assert!(self::paint(&mut r, &stroke_a).unwrap());
    let (a_px, b_px, bg_px) = sample_at(&r, &mut presenter);
    assert!(tinted(a_px), "A must be visible while A finishes: {a_px:?}");
    assert!(untinted(b_px), "B must be untinted before B starts: {b_px:?}");
    assert!(untinted(bg_px), "background must be untinted: {bg_px:?}");

    let a_result = crate::test_support::wait_until("A capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(a_result.changed);
    let sel_a = Selection::pixels(a_result.pixels);

    let mut stroke_b = request(1202, sel_a.clone(), SelectionPaintMode::Add, 1.);
    stroke_b.dabs[0].center = Point { x: 400., y: 100. };
    stroke_b.dabs[0].radii = [16.; 2];
    stroke_b.finish = false;
    assert!(self::paint(&mut r, &stroke_b).unwrap());

    let (a_before_outline, b_before_outline, bg_before_outline) = sample_at(&r, &mut presenter);
    assert!(tinted(a_before_outline), "A must remain visible while B is active before set_selection_outline: {a_before_outline:?}");
    assert!(tinted(b_before_outline), "B must be visible while B is active: {b_before_outline:?}");
    assert!(untinted(bg_before_outline), "background must stay untinted: {bg_before_outline:?}");

    r.set_selection_outline(Some(&sel_a)).unwrap();
    let (a_during_b, b_during_b, _) = sample_at(&r, &mut presenter);
    assert!(tinted(a_during_b), "A must remain visible while B is active after set_selection_outline: {a_during_b:?}");
    assert!(tinted(b_during_b), "B must remain visible: {b_during_b:?}");

    r.cancel_selection_paint();
    let (a_after_cancel, b_after_cancel, _) = sample_at(&r, &mut presenter);
    assert!(tinted(a_after_cancel), "A must remain visible after cancelling B: {a_after_cancel:?}");
    assert!(untinted(b_after_cancel), "cancelled B must clear: {b_after_cancel:?}");

    let mut stroke_b2 = request(1203, sel_a.clone(), SelectionPaintMode::Add, 1.);
    stroke_b2.dabs[0].center = Point { x: 400., y: 100. };
    stroke_b2.dabs[0].radii = [16.; 2];
    stroke_b2.finish = true;
    assert!(self::paint(&mut r, &stroke_b2).unwrap());
    let (a_finishing, b_finishing, _) = sample_at(&r, &mut presenter);
    assert!(tinted(a_finishing), "A must remain visible while B2 finishes: {a_finishing:?}");
    assert!(tinted(b_finishing), "B2 must be visible while finishing: {b_finishing:?}");

    let b_result = crate::test_support::wait_until("B2 capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(b_result.changed);
    let sel_ab = Selection::pixels(b_result.pixels);
    r.set_selection_outline(Some(&sel_ab)).unwrap();
    let (a_final, b_final, bg_final) = sample_at(&r, &mut presenter);
    assert!(tinted(a_final), "A must remain visible in combined result: {a_final:?}");
    assert!(tinted(b_final), "B must be visible in combined result: {b_final:?}");
    assert!(untinted(bg_final), "background must stay untinted: {bg_final:?}");
}

#[test]
fn far_symmetry_selection_dabs_allocate_only_touched_pages() {
    let mut r = limited_renderer(512 << 10);
    r.document_extent = [1024, 1024];
    let guide_1024 = layer_core::Symmetry {
        center: Point { x: 512., y: 512. },
        axis: Point { x: 0., y: -1. },
        mode: layer_core::SymmetryMode::Rotate,
        sections: 2,
    };
    let mut req = request(1250, Selection::empty(), SelectionPaintMode::Add, 1.);
    req.dabs[0].center = Point { x: 128., y: 128. };
    req.dabs[0].radii = [12.; 2];
    req.style.symmetry = Some(layer_render::DabSymmetry { guide: guide_1024, placed: false });
    req.dabs = req.style.placements(req.dabs[0]).collect();
    req.style.symmetry.as_mut().unwrap().placed = true;
    req.finish = true;
    assert_eq!(req.dabs.len(), 2);
    assert!(self::paint(&mut r, &req).expect("two-page symmetry tap must fit on 512 KiB renderer"));
    let expected_readback = 32 + 2 * 32 + 2 * (layer_core::SELECTION_PAGE_WORDS as u64 * 4);
    {
        let painter = r.selection_painter.as_ref().unwrap();
        let active = painter.active.as_ref().unwrap();
        assert_eq!(active.pages.len(), 2, "1024^2 symmetry tap must allocate only 2 float footprints");
        assert_eq!(painter.pending_readback_bytes(), expected_readback, "1024^2 symmetry tap readback must be 2 pages");
    }
    let result_1024 = crate::test_support::wait_until("1024 symmetry capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(result_1024.changed);
    let (_, pages_1024) = result_1024.pixels.paged_parts().unwrap();
    assert_eq!(pages_1024.len(), 2);
    let sel_1024 = Selection::pixels(result_1024.pixels);
    r.set_selection_outline(Some(&sel_1024)).expect("two-page symmetry result fits 512 KiB outline");
    assert_eq!(value(&sel_1024, 128, 128), 255);
    assert_eq!(value(&sel_1024, 896, 896), 255);
    assert_eq!(value(&sel_1024, 512, 512), 0);

    let mut big = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut big,
        FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "sym4k").scene(), [128; 2]) },
    );
    big.document_extent = [4000, 4000];
    let guide_4000 = layer_core::Symmetry {
        center: Point { x: 2000., y: 2000. },
        axis: Point { x: 0., y: -1. },
        mode: layer_core::SymmetryMode::Rotate,
        sections: 2,
    };
    let mut req4k = request(1251, Selection::empty(), SelectionPaintMode::Add, 1.);
    req4k.dabs[0].center = Point { x: 104., y: 104. };
    req4k.dabs[0].radii = [12.; 2];
    req4k.style.symmetry = Some(layer_render::DabSymmetry { guide: guide_4000, placed: false });
    req4k.dabs = req4k.style.placements(req4k.dabs[0]).collect();
    req4k.style.symmetry.as_mut().unwrap().placed = true;
    req4k.finish = true;
    assert_eq!(req4k.dabs.len(), 2);
    assert!(self::paint(&mut big, &req4k).unwrap());
    {
        let painter = big.selection_painter.as_ref().unwrap();
        let active = painter.active.as_ref().unwrap();
        assert_eq!(active.pages.len(), 2, "4000^2 far symmetry copies must allocate only 2 float footprints");
        assert_eq!(painter.pending_readback_bytes(), expected_readback, "4000^2 far symmetry readback must be 2 pages");
        assert!(active.output_bytes() < 256 << 10, "4000^2 output must stay bounded to 2 pages, got {}", active.output_bytes());
    }
    let result_4k = crate::test_support::wait_until("4000 symmetry capture timed out", || big.take_selection_paint().ok_or(())).unwrap();
    assert!(result_4k.changed);
    let (_, pages_4k) = result_4k.pixels.paged_parts().unwrap();
    assert_eq!(pages_4k.len(), 2);
    let sel_4k = Selection::pixels(result_4k.pixels);
    assert_eq!(value(&sel_4k, 104, 104), 255);
    assert_eq!(value(&sel_4k, 3896, 3896), 255);
    assert_eq!(value(&sel_4k, 2000, 2000), 0);
}

fn submit_and_receive(r: &mut WgpuRasterizer, mut req: SelectionPaint) -> Selection {
    req.finish = true;
    assert!(self::paint(r, &req).unwrap());
    let reply = crate::test_support::wait_until("selection paint capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(reply.changed, "real dab test must produce a changed result");
    Selection::pixels(reply.pixels)
}

fn display_formula_bytes(
    extent: [u32; 2],
    affine: layer_core::Affine,
    inverted: bool,
    sample: impl Fn(i32, i32) -> f32,
) -> Vec<u8> {
    let translation = affine.0[..4] == [1., 0., 0., 1.];
    let inv = affine.inverse().unwrap();
    let mut out = vec![0u8; (extent[0] * extent[1]) as usize];
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let p = Point { x: x as f32 + 0.5, y: y as f32 + 0.5 };
            let local = inv.map(p);
            let covered = if translation {
                sample(local.x.floor() as i32, local.y.floor() as i32)
            } else {
                let qx = local.x - 0.5;
                let qy = local.y - 0.5;
                let bx = qx.floor() as i32;
                let by = qy.floor() as i32;
                let fx = qx - bx as f32;
                let fy = qy - by as f32;
                let a = sample(bx, by);
                let b = sample(bx + 1, by);
                let c = sample(bx, by + 1);
                let d = sample(bx + 1, by + 1);
                let top = a + (b - a) * fx;
                let bot = c + (d - c) * fx;
                top + (bot - top) * fy
            };
            let v = if inverted { 1. - covered } else { covered };
            out[(y * extent[0] + x) as usize] = (v.clamp(0., 1.) * 255. + 0.5).floor().min(255.) as u8;
        }
    }
    out
}

fn flat_from_bytes(extent: [u32; 2], bytes: &[u8]) -> Selection {
    let stride = extent[0].div_ceil(4) as usize;
    let mut words = vec![0u32; stride * extent[1] as usize];
    for y in 0..extent[1] as usize {
        for x in 0..extent[0] as usize {
            words[y * stride + x / 4] |= u32::from(bytes[y * extent[0] as usize + x]) << ((x % 4) * 8);
        }
    }
    Selection::pixels(Arc::new(
        layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap(),
    ))
}

#[test]
fn real_dab_over_transformed_u4_and_inverted_contour_matches_display_formula() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let extent = [512u32, 256];
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document(extent, "eval").scene(), extent) },
    );

    let mut page0 = vec![0u32; layer_core::SELECTION_PAGE_WORDS];
    for y in 40..200u32 {
        for x in 100..220u32 {
            page0[(y * 64 + x / 4) as usize] |= 0xffu32 << ((x % 4) * 8);
        }
    }
    let paged_hard = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::from_pages(
            extent,
            layer_core::SelectionPageBase::Uniform(0),
            layer_core::SelectionPages::from([([0, 0], (Arc::from(page0), [100, 40, 220, 200]))]),
        )
        .unwrap(),
    ));
    let frac_move = layer_core::Affine::translation(Point { x: 0.25, y: 0. });
    let moved_paged = paged_hard.transformed(frac_move).unwrap();
    let ref_moved_bytes = display_formula_bytes(extent, frac_move, false, |x, y| {
        if (100..220).contains(&x) && (40..200).contains(&y) { 1. } else { 0. }
    });
    assert_eq!(ref_moved_bytes[(100 * extent[0] + 100) as usize], 255);
    let mut req_moved = request(1301, moved_paged, SelectionPaintMode::Add, 1.);
    req_moved.dabs[0].center = Point { x: 400., y: 100. };
    req_moved.dabs[0].radii = [16.; 2];
    let out_moved = submit_and_receive(&mut r, req_moved.clone());
    let mut req_moved_ref = req_moved;
    req_moved_ref.id = 1302;
    req_moved_ref.before = Arc::new(flat_from_bytes(extent, &ref_moved_bytes));
    let out_moved_ref = submit_and_receive(&mut r, req_moved_ref);
    assert_eq!(value(&out_moved, 100, 100), 255, "fractional move untouched edge must stay 255");
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            assert_eq!(value(&out_moved, x, y), value(&out_moved_ref, x, y), "fractional move mismatch at ({x},{y})");
            if x < 256 {
                assert_eq!(value(&out_moved, x, y), ref_moved_bytes[(y * extent[0] + x) as usize], "untouched page mismatch at ({x},{y})");
            }
        }
    }

    let u4_stride = extent[0].div_ceil(8) as usize;
    let mut u4_words = vec![0u32; u4_stride * extent[1] as usize];
    for y in 40..200u32 {
        for x in 100..180u32 {
            u4_words[y as usize * u4_stride + (x / 8) as usize] |= 1u32 << ((x % 8) * 4);
        }
    }
    let u4_sel = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::new(extent, [100, 40, 180, 200], u4_words).unwrap(),
    ));
    let scale_x2 = layer_core::Affine([2., 0., 0., 1., 0., 0.]);
    let scaled_u4 = u4_sel.transformed(scale_x2).unwrap();
    let ref_u4_bytes = display_formula_bytes(extent, scale_x2, false, |x, y| {
        if (100..180).contains(&x) && (40..200).contains(&y) { 0.25 } else { 0. }
    });
    assert_eq!(ref_u4_bytes[(100 * extent[0] + 200) as usize], 48);
    for (idx, dab_x) in [40f32, 400f32].into_iter().enumerate() {
        let mut req = request(1310 + idx as u64 * 2, scaled_u4.clone(), SelectionPaintMode::Add, 1.);
        req.dabs[0].center = Point { x: dab_x, y: 100. };
        req.dabs[0].radii = [12.; 2];
        let out = submit_and_receive(&mut r, req.clone());
        let mut req_ref = req;
        req_ref.id += 1;
        req_ref.before = Arc::new(flat_from_bytes(extent, &ref_u4_bytes));
        let out_ref = submit_and_receive(&mut r, req_ref);
        assert_eq!(value(&out, 200, 100), 48, "scaled u4 with dab at x={dab_x} must produce 48");
        for y in 0..extent[1] {
            for x in 0..extent[0] {
                assert_eq!(value(&out, x, y), value(&out_ref, x, y), "scaled u4 (dab_x={dab_x}) mismatch at ({x},{y})");
            }
        }
    }

    let angle = 10f32.to_radians();
    let (cos, sin) = (angle.cos(), angle.sin());
    let rot = layer_core::Affine([cos, sin, -sin, cos, 160. - cos * 160. + sin * 128., 128. - sin * 160. - cos * 128.]);
    for inverted in [false, true] {
        let rotated = Selection { inverted, ..paged_hard.transformed(rot).unwrap() };
        let ref_rot_bytes = display_formula_bytes(extent, rot, inverted, |x, y| {
            if (100..220).contains(&x) && (40..200).contains(&y) { 1. } else { 0. }
        });
        let mode = if inverted { SelectionPaintMode::Subtract } else { SelectionPaintMode::Add };
        let mut req = request(1320 + u64::from(inverted) * 2, rotated, mode, 1.);
        req.dabs[0].center = Point { x: 400., y: 128. };
        req.dabs[0].radii = [16.; 2];
        let out = submit_and_receive(&mut r, req.clone());
        let mut req_ref = req;
        req_ref.id += 1;
        req_ref.before = Arc::new(flat_from_bytes(extent, &ref_rot_bytes));
        let out_ref = submit_and_receive(&mut r, req_ref);
        for y in 0..extent[1] {
            for x in 0..extent[0] {
                assert_eq!(value(&out, x, y), value(&out_ref, x, y), "rotated (inverted={inverted}) mismatch at ({x},{y})");
                if x < 256 {
                    assert_eq!(value(&out, x, y), ref_rot_bytes[(y * extent[0] + x) as usize], "rotated untouched page mismatch at ({x},{y})");
                }
            }
        }
    }

    let extent_sq = [512u32, 512];
    r.document_extent = extent_sq;
    let inv_rect = Selection {
        inverted: true,
        ..Selection::polygon(vec![
            Point { x: 100.5, y: 4. },
            Point { x: 450., y: 4. },
            Point { x: 450., y: 508. },
            Point { x: 100.5, y: 508. },
        ])
        .unwrap()
    };
    let mut ref_contour_bytes = vec![255u8; (extent_sq[0] * extent_sq[1]) as usize];
    for y in 4..508u32 {
        ref_contour_bytes[(y * extent_sq[0] + 100) as usize] = 128;
        for x in 101..450u32 {
            ref_contour_bytes[(y * extent_sq[0] + x) as usize] = 0;
        }
    }
    let mut req_inv = request(1330, inv_rect, SelectionPaintMode::Subtract, 1.);
    req_inv.dabs[0].center = Point { x: 50., y: 100. };
    req_inv.dabs[0].radii = [12.; 2];
    let out_inv = submit_and_receive(&mut r, req_inv.clone());
    let mut req_inv_ref = req_inv;
    req_inv_ref.id = 1331;
    req_inv_ref.before = Arc::new(flat_from_bytes(extent_sq, &ref_contour_bytes));
    let out_inv_ref = submit_and_receive(&mut r, req_inv_ref);
    assert_eq!(value(&out_inv, 100, 100), 128, "inverted contour touched page edge must be 128");
    assert_eq!(value(&out_inv, 100, 300), 128, "inverted contour untouched page edge must be 128");
    for y in 0..extent_sq[1] {
        for x in 0..extent_sq[0] {
            assert_eq!(value(&out_inv, x, y), value(&out_inv_ref, x, y), "inverted contour mismatch at ({x},{y})");
            if y >= 256 {
                assert_eq!(value(&out_inv, x, y), ref_contour_bytes[(y * extent_sq[0] + x) as usize], "inverted contour untouched page mismatch at ({x},{y})");
            }
        }
    }
}

#[test]
fn eighth_mark_and_513_flat_subtraction_refused_before_history_on_512k_renderer() {
    let mut r = limited_renderer(512 << 10);
    r.document_extent = [1024, 1024];
    let mut current = Selection::empty();
    let mut id = 1350u64;
    for [px, py] in [[0, 0], [1, 0], [2, 0], [3, 0], [0, 1], [1, 1], [2, 1]] {
        let mut req = request(id, current, SelectionPaintMode::Add, 1.);
        req.dabs[0].center = Point { x: px as f32 * 256. + 128., y: py as f32 * 256. + 128. };
        req.dabs[0].radii = [16.; 2];
        id += 1;
        current = submit_and_receive(&mut r, req);
        r.set_selection_outline(Some(&current)).expect("first seven marks fit 512 KiB outline");
    }

    let mut eighth = request(id, current, SelectionPaintMode::Add, 1.);
    eighth.dabs[0].center = Point { x: 3. * 256. + 128., y: 256. + 128. };
    eighth.dabs[0].radii = [16.; 2];
    eighth.finish = true;
    match self::paint(&mut r, &eighth) {
        Err(GpuRasterError::StrokeMemory) => {}
        Ok(true) => {
            let reply = crate::test_support::wait_until("8th capture timed out", || r.take_selection_paint().ok_or(()));
            match reply {
                Err(GpuRasterError::StrokeMemory) => {}
                Ok(ok) => {
                    let sel = Selection::pixels(ok.pixels);
                    r.set_selection_outline(Some(&sel)).expect("any accepted 8th mark must be displayable without SizeOverflow");
                }
                Err(other) => panic!("expected StrokeMemory, got {other:?}"),
            }
        }
        other => panic!("expected StrokeMemory or Ok(true), got {other:?}"),
    }

    let mut r513 = limited_renderer(512 << 10);
    let extent_513 = [513u32, 513];
    r513.document_extent = extent_513;
    let stride = extent_513[0].div_ceil(4) as usize;
    let mut words = vec![u32::MAX; stride * extent_513[1] as usize];
    let last_mask = (1u32 << ((extent_513[0] % 4) * 8)) - 1;
    for y in 0..extent_513[1] as usize {
        words[y * stride + stride - 1] = last_mask;
    }
    let flat_513 = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::bytes(extent_513, [0, 0, extent_513[0], extent_513[1]], words).unwrap(),
    ));
    r513.set_selection_outline(Some(&flat_513)).expect("513^2 flat byte mask fits 512 KiB");
    let mut sub = request(1360, flat_513, SelectionPaintMode::Subtract, 1.);
    sub.dabs[0].center = Point { x: 100., y: 100. };
    sub.dabs[0].radii = [16.; 2];
    sub.finish = true;
    match self::paint(&mut r513, &sub) {
        Err(GpuRasterError::StrokeMemory) => {}
        Ok(true) => {
            let reply = crate::test_support::wait_until("513 capture timed out", || r513.take_selection_paint().ok_or(()));
            match reply {
                Err(GpuRasterError::StrokeMemory) => {}
                Ok(ok) => {
                    let sel = Selection::pixels(ok.pixels);
                    r513.set_selection_outline(Some(&sel)).expect("any accepted 513^2 subtraction must be displayable without SizeOverflow");
                }
                Err(other) => panic!("expected StrokeMemory, got {other:?}"),
            }
        }
        other => panic!("expected StrokeMemory or Ok(true), got {other:?}"),
    }
}

#[test]
fn second_dab_display_and_move_hit_on_4000x4000_bounded_by_changed_pages() {
    let extent = [4000u32, 4000];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "perf4k").scene(), [128; 2]) },
    );
    r.document_extent = extent;

    let point_count = 2000usize;
    let lasso_points: Vec<Point> = (0..point_count)
        .map(|i| {
            let a = i as f32 * std::f32::consts::TAU / point_count as f32;
            let rad = 1800. + 150. * (7. * a).sin();
            Point { x: 2000. + rad * a.cos(), y: 2000. + rad * a.sin() }
        })
        .collect();
    let lasso = Selection::polygon(lasso_points).unwrap();

    let mut first_req = request(1370, lasso, SelectionPaintMode::Subtract, 1.);
    first_req.dabs[0].center = Point { x: 1080., y: 1080. };
    first_req.dabs[0].radii = [32.; 2];
    let first = submit_and_receive(&mut r, first_req);
    r.set_selection_outline(Some(&first)).unwrap();
    let first_buf = r.display_selection.as_ref().unwrap().1.clone();
    let first_resident = match &first.shape {
        layer_core::SelectionShape::Pixels(p) => p.resident_bytes(),
        _ => panic!("expected pixels"),
    };

    let before = crate::test_support::PassCounts::snapshot();
    let mut second_req = request(1371, first.clone(), SelectionPaintMode::Subtract, 1.);
    second_req.dabs[0].center = Point { x: 2000., y: 2000. };
    second_req.dabs[0].radii = [32.; 2];
    second_req.finish = true;
    assert!(self::paint(&mut r, &second_req).unwrap());
    let readback_bytes = r.selection_painter.as_ref().unwrap().pending_readback_bytes();
    assert_eq!(readback_bytes, 65_600, "second dab readback must be 1 page");
    let second_reply = crate::test_support::wait_until("second 4k capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(second_reply.changed);
    let second = Selection::pixels(second_reply.pixels.clone());
    r.set_selection_outline(Some(&second)).unwrap();

    let page_and_table_bound = layer_core::SELECTION_PAGE_WORDS as u64 * 4 + 16 * 16 * 4 + 64;
    let c = crate::test_support::PassCounts::snapshot().delta(before);
    let second_buf = &r.display_selection.as_ref().unwrap().1;
    assert_ne!(
        *second_buf, first_buf,
        "each selection version must have its own unchanging GPU buffer"
    );
    assert_eq!(second_buf.size(), first_buf.size());
    assert!(c.buffer_writes <= 2, "expected at most 2 buffer writes, got {}", c.buffer_writes);
    assert_eq!(c.selection_cpu_pages, 0, "second dab must copy unchanged pages on GPU without CPU page upload");
    assert!(
        c.selection_gpu_write <= page_and_table_bound,
        "GPU bytes written from CPU on second dab + display exceeded header + table: {}",
        c.selection_gpu_write
    );
    assert!(
        c.selection_cpu_alloc <= page_and_table_bound,
        "CPU bytes allocated on second dab + display exceeded header + table: {}",
        c.selection_cpu_alloc
    );
    let second_resident = second_reply.pixels.resident_bytes();
    assert_eq!(
        second_resident.saturating_sub(first_resident),
        layer_core::SELECTION_PAGE_WORDS * 4,
        "second version must retain only 1 additional changed page on CPU"
    );
    let move_bounds = second.coverage_bounds();
    assert!(!move_bounds.is_empty());
    assert_eq!(
        second_reply.pixels.resident_bytes(),
        second_resident,
        "Move hit coverage_bounds must not materialize flat bytes or allocate"
    );
}

#[test]
fn canceled_stroke_restores_cached_paged_selection_screen_byte_for_byte() {
    let extent = [512u32, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "cancel-cached");
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "cancel cached target").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let view = crate::test_support::view(extent);
    let render = |r: &WgpuRasterizer, presenter: &mut crate::ViewportPresenter| -> Vec<u8> {
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        page_bytes(r, &target)
    };

    let mut req0 = request(1380, Selection::empty(), SelectionPaintMode::Add, 1.);
    req0.dabs[0].center = Point { x: 100., y: 100. };
    req0.dabs[0].radii = [20.; 2];
    let s0 = submit_and_receive(&mut r, req0);
    r.set_selection_outline(Some(&s0)).unwrap();
    let buf0 = r.display_selection.as_ref().unwrap().1.clone();

    let mut req1 = request(1381, s0, SelectionPaintMode::Add, 1.);
    req1.dabs[0].center = Point { x: 380., y: 120. };
    req1.dabs[0].radii = [20.; 2];
    let s1 = submit_and_receive(&mut r, req1);
    r.set_selection_outline(Some(&s1)).unwrap();
    let buf1 = r.display_selection.as_ref().unwrap().1.clone();
    assert_ne!(buf1, buf0, "s1 must keep its own unchanging GPU buffer");
    let screen_s1 = render(&r, &mut presenter);

    let mut live_from_s1 = request(1382, s1.clone(), SelectionPaintMode::Add, 1.);
    live_from_s1.dabs[0].center = Point { x: 180., y: 180. };
    live_from_s1.dabs[0].radii = [24.; 2];
    live_from_s1.finish = false;
    assert!(self::paint(&mut r, &live_from_s1).unwrap());
    let screen_during_live = render(&r, &mut presenter);
    assert_ne!(screen_during_live, screen_s1, "active stroke preview must appear on screen");
    r.cancel_selection_paint();
    assert_eq!(render(&r, &mut presenter), screen_s1, "canceling stroke over cached buffer must restore screen byte for byte");

    let mut req2 = request(1383, s1.clone(), SelectionPaintMode::Add, 1.);
    req2.dabs[0].center = Point { x: 420., y: 180. };
    req2.dabs[0].radii = [20.; 2];
    let s2 = submit_and_receive(&mut r, req2);
    r.set_selection_outline(Some(&s1)).unwrap();
    assert_eq!(r.display_selection.as_ref().unwrap().1, buf1);
    assert_eq!(render(&r, &mut presenter), screen_s1);

    let mut live_from_s2 = request(1384, s2, SelectionPaintMode::Add, 1.);
    live_from_s2.dabs[0].center = Point { x: 300., y: 100. };
    live_from_s2.dabs[0].radii = [24.; 2];
    live_from_s2.finish = false;
    assert!(self::paint(&mut r, &live_from_s2).unwrap());
    assert_ne!(render(&r, &mut presenter), screen_s1, "active stroke from s2 must appear on screen");
    r.cancel_selection_paint();
    assert_eq!(
        render(&r, &mut presenter),
        screen_s1,
        "canceling stroke sharing cached buffer base must leave displayed selection intact byte for byte"
    );
}

#[test]
fn finished_selection_stroke_waits_through_temporary_ram_dip_like_paint_stroke() {
    use layer_core::{DeviceMemoryFacts, MemoryBudget, MemoryClass, MemoryFacts, MemoryOwnerKind as Kind, MemoryReport};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const MIB: u64 = 1024 * 1024;
    let facts_at = |avail: u64, free_commit: u64| MemoryFacts {
        total_bytes: Some(7939 * MIB),
        available_bytes: Some(avail),
        process_limit_bytes: Some(9250 * MIB + free_commit),
        process_used_bytes: Some(9250 * MIB),
        ..Default::default()
    };
    for avail_dip in [false, true] {
        let budget = MemoryBudget::with_facts(facts_at(3340 * MIB, 1557 * MIB));
        let mut r = crate::memory::memory_tests::renderer_in_budget(
            Default::default(),
            DeviceMemoryFacts { budget_bytes: Some(3969 * MIB), unified: true, ..Default::default() },
            budget.clone(),
        )
        .unwrap();
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_in = wakes.clone();
        r.set_preparation_wake(Arc::new(move || { wakes_in.fetch_add(1, Ordering::AcqRel); }));
        let other = budget.register_owner(Kind::Other, MemoryClass::Pinned, Some(budget.snapshot().devices[0].device));
        crate::test_support::submit_settled(
            &mut r,
            FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "ram-dip").scene(), [128; 2]) },
        );
        r.document_extent = [1024, 1024];
        pollster::block_on(r.compilation.prepare_all(r.recipes.selection_paint.pipelines.iter().chain(r.selection_clip.pipelines()))).unwrap();

        let mut ram_ms = 2_000u64;
        let dipped = if avail_dip { 900 * MIB } else { 2750 * MIB };
        budget.update_ram(facts_at(dipped, 0), ram_ms);
        budget.update_ram(facts_at(dipped, 1350 * MIB), ram_ms + 1_000);
        ram_ms += 2_000;
        let braked = budget.ram_limit_bytes();
        let pinned = budget.snapshot().ram_pinned_bytes;
        let held = braked.saturating_sub(pinned).saturating_sub(32 * 1024);
        other.report(MemoryReport { ram_bytes: held, pinned_ram_bytes: held, ..Default::default() });
        budget.flush_reports();
        assert!(budget.import_headroom_bytes() < 64 * 1024, "avail_dip={avail_dip}: braked headroom must be below 1 page");

        let mut req = request(1390 + u64::from(avail_dip), Selection::empty(), SelectionPaintMode::Add, 1.);
        req.dabs[0].center = Point { x: 128., y: 128. };
        req.dabs[0].radii = [20.; 2];
        req.finish = true;
        assert!(r.paint_selection(&req).unwrap(), "avail_dip={avail_dip}: selection stroke submits once and waits at readback admission");
        let reply = if avail_dip {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                let _ = r.device.poll(wgpu::PollType::Poll);
                if let Some(reply) = r.take_selection_paint() {
                    panic!("avail_dip=true: finished selection stroke must wait on temporary dip, got {:?}", reply.map(|ok| ok.changed));
                }
                if r.selection_paint_outstanding() == Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Residency)) {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "avail_dip=true: capture never entered RAM dip wait");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait, "waiting on RAM sample must not poll");
            let before = wakes.load(Ordering::Acquire);
            budget.update_ram(facts_at(2750 * MIB, 1350 * MIB), ram_ms);
            assert!(wakes.load(Ordering::Acquire) > before, "budget update must wake waiting selection stroke");
            r.take_selection_paint().expect("capture must complete on the first recovered RAM sample")
                .expect("finished selection stroke must succeed once brake lifts")
        } else {
            crate::test_support::wait_until("ram dip selection capture timed out", || r.take_selection_paint().ok_or(()))
                .expect("avail_dip=false: finished selection stroke must release regrowth brake immediately")
        };
        assert!(reply.changed);
        let sel = Selection::pixels(reply.pixels);
        assert_eq!(value(&sel, 128, 128), 255);
    }
}

#[test]
fn removing_lowest_page_keeps_brush_clip_bytes_valid_for_identity_translated_and_inverted() {
    let extent = [768u32, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document(extent, "clip-low-slot").scene(), extent) },
    );
    let mut cur = Selection::empty();
    for (id, x) in [(1401u64, 100.), (1402, 360.), (1403, 620.)] {
        let mut req = request(id, cur, SelectionPaintMode::Add, 1.);
        req.dabs[0].center = Point { x, y: 100. };
        req.dabs[0].radii = [16.; 2];
        cur = submit_and_receive(&mut r, req);
        r.set_selection_outline(Some(&cur)).unwrap();
    }
    let mut erase = request(1404, cur, SelectionPaintMode::Subtract, 1.);
    erase.dabs[0].center = Point { x: 100., y: 100. };
    erase.dabs[0].radii = [48.; 2];
    let erased = submit_and_receive(&mut r, erase);
    r.set_selection_outline(Some(&erased)).unwrap();
    let layer_core::SelectionShape::Pixels(px) = &erased.shape else { panic!("expected pixels") };
    let (_, pages) = px.paged_parts().unwrap();
    assert!(!pages.contains_key(&[0, 0]) && pages.contains_key(&[1, 0]) && pages.contains_key(&[2, 0]));

    let read_clip_pixel = |r: &mut WgpuRasterizer, sel: &Selection, x: u32, y: u32| -> u8 {
        let mut encoder = crate::submission::CommandEncoder::new(
            &r.device,
            &wgpu::CommandEncoderDescriptor { label: Some("prepare clip check") },
        );
        r.selection_clip.prepare(&r.device, &mut encoder, extent, &Arc::new(sel.clone())).unwrap();
        let buf = r.selection_clip.buffer.as_ref().unwrap().clone();
        r.last_submission = encoder.submit(&r.queue);
        let bytes = crate::test_support::buffer_bytes(r, &buf);
        let words: Vec<u32> = bytes.as_chunks::<4>().0.iter().map(|b| u32::from_le_bytes(*b)).collect();
        let [rx, ry, rw, rh, inv, fmt, ox_bits, oy_bits] = [words[0], words[1], words[2], words[3], words[4], words[5], words[6], words[7]];
        let (ox, oy) = (f32::from_bits(ox_bits), f32::from_bits(oy_bits));
        let lx = ((x as f32 + 0.5) - ox).floor() as i32 - rx as i32;
        let ly = ((y as f32 + 0.5) - oy).floor() as i32 - ry as i32;
        let raw = if lx < 0 || ly < 0 || lx >= rw as i32 || ly >= rh as i32 {
            0u8
        } else if fmt >= 3 {
            let [ux, uy] = [lx as u32, ly as u32];
            let pw = rw.div_ceil(256);
            let ph = rh.div_ceil(256);
            let table_len = (pw * ph) as usize;
            let slot = words[8 + ((uy / 256) * pw + (ux / 256)) as usize];
            if slot == 0 {
                if fmt == 4 { 255 } else { 0 }
            } else {
                let word_idx = 8 + table_len + (slot as usize - 1) * layer_core::SELECTION_PAGE_WORDS + (uy as usize % 256) * 64 + (ux as usize % 256) / 4;
                assert!(word_idx < words.len(), "clip buffer truncated: slot={slot} word_idx={word_idx} len={}", words.len());
                ((words[word_idx] >> ((ux % 4) * 8)) & 255) as u8
            }
        } else {
            let stride = rw.div_ceil(4) as usize;
            let word = words[8 + ly as usize * stride + lx as usize / 4];
            ((word >> ((lx as u32 % 4) * 8)) & 255) as u8
        };
        if inv != 0 { 255 - raw } else { raw }
    };

    assert_eq!(read_clip_pixel(&mut r, &erased, 100, 100), 0, "identity erased page");
    assert_eq!(read_clip_pixel(&mut r, &erased, 360, 100), 255, "identity middle page");
    assert_eq!(read_clip_pixel(&mut r, &erased, 620, 100), 255, "identity high page");

    let translated = erased.transformed(layer_core::Affine([1., 0., 0., 1., 12., 8.])).unwrap();
    assert_eq!(read_clip_pixel(&mut r, &translated, 112, 108), 0, "translated erased page");
    assert_eq!(read_clip_pixel(&mut r, &translated, 372, 108), 255, "translated middle page");
    assert_eq!(read_clip_pixel(&mut r, &translated, 632, 108), 255, "translated high page");

    let inverted = Selection { inverted: true, ..erased };
    assert_eq!(read_clip_pixel(&mut r, &inverted, 100, 100), 255, "inverted erased page");
    assert_eq!(read_clip_pixel(&mut r, &inverted, 360, 100), 0, "inverted middle page");
    assert_eq!(read_clip_pixel(&mut r, &inverted, 620, 100), 0, "inverted high page");
}

#[test]
fn presenter_undo_redo_across_two_versions_and_capture_held_show_exact_pixels() {
    let extent = [512u32, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "undo-redo-held");
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "undo redo target").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let view = crate::test_support::view(extent);
    let render = |r: &WgpuRasterizer, presenter: &mut crate::ViewportPresenter| -> Vec<u8> {
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        page_bytes(r, &target)
    };

    let mut req_a = request(1410, Selection::empty(), SelectionPaintMode::Add, 1.);
    req_a.dabs[0].center = Point { x: 80., y: 100. };
    req_a.dabs[0].radii = [18.; 2];
    let a = submit_and_receive(&mut r, req_a);
    r.set_selection_outline(Some(&a)).unwrap();
    let frame_a = render(&r, &mut presenter);

    let mut req_ab = request(1411, a.clone(), SelectionPaintMode::Add, 1.);
    req_ab.dabs[0].center = Point { x: 140., y: 100. };
    req_ab.dabs[0].radii = [18.; 2];
    let ab = submit_and_receive(&mut r, req_ab);
    r.set_selection_outline(Some(&ab)).unwrap();
    let frame_ab = render(&r, &mut presenter);
    assert_ne!(frame_ab, frame_a);

    let mut req_abc = request(1412, ab.clone(), SelectionPaintMode::Add, 1.);
    req_abc.dabs[0].center = Point { x: 200., y: 100. };
    req_abc.dabs[0].radii = [18.; 2];
    let abc = submit_and_receive(&mut r, req_abc);
    r.set_selection_outline(Some(&abc)).unwrap();
    let frame_abc = render(&r, &mut presenter);
    assert_ne!(frame_abc, frame_ab);

    r.set_selection_outline(Some(&ab)).unwrap();
    r.set_selection_outline(Some(&a)).unwrap();
    assert_eq!(render(&r, &mut presenter), frame_a, "two Undos between presents must display A");

    r.set_selection_outline(Some(&ab)).unwrap();
    r.set_selection_outline(Some(&abc)).unwrap();
    assert_eq!(render(&r, &mut presenter), frame_abc, "two Redos between presents must display ABC");

    r.set_selection_outline(Some(&a)).unwrap();
    assert_eq!(render(&r, &mut presenter), frame_a);
    r.set_selection_outline(Some(&ab)).unwrap();
    let held = presenter.capture_held(&r.device, &r.queue).expect("presenter must capture held frame");
    let held_bytes = page_bytes(&r, held.canvas.as_ref().unwrap().texture());
    let px = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
        let o = ((y * extent[0] + x) * 4) as usize;
        buf[o..o + 4].try_into().unwrap()
    };
    let tinted = |p: [u8; 4]| p[0] > p[1].saturating_add(15);
    let untinted = |p: [u8; 4]| p[0] == p[1] && p[1] == p[2];
    assert!(tinted(px(&held_bytes, 80, 100)), "held capture must still show A: {:?}", px(&held_bytes, 80, 100));
    assert!(untinted(px(&held_bytes, 140, 100)), "held capture must not leak unpresented AB: {:?}", px(&held_bytes, 140, 100));
}

#[test]
fn collected_selection_stays_visible_before_publication_and_disappears_on_withdrawal() {
    let extent = [512u32, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "collect-withdraw");
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "collect withdraw target").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let view = crate::test_support::view(extent);
    let render = |r: &WgpuRasterizer, presenter: &mut crate::ViewportPresenter| -> Vec<u8> {
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        page_bytes(r, &target)
    };
    let at = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
        let o = ((y * extent[0] + x) * 4) as usize;
        buf[o..o + 4].try_into().unwrap()
    };
    let tinted = |p: [u8; 4]| p[0] > p[1].saturating_add(15);

    let frame_empty = render(&r, &mut presenter);

    let mut req_a = request(1420, Selection::empty(), SelectionPaintMode::Add, 1.);
    req_a.dabs[0].center = Point { x: 100., y: 100. };
    req_a.dabs[0].radii = [18.; 2];
    req_a.finish = true;
    assert!(self::paint(&mut r, &req_a).unwrap());
    let frame_finishing = render(&r, &mut presenter);
    assert!(tinted(at(&frame_finishing, 100, 100)), "A must be visible while finishing");

    let reply_a = crate::test_support::wait_until("A collect timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(reply_a.changed);
    let frame_collected = render(&r, &mut presenter);
    assert!(
        tinted(at(&frame_collected, 100, 100)),
        "A must stay visible between collection and publication: {:?}",
        at(&frame_collected, 100, 100)
    );

    r.cancel_selection_paint();
    let frame_withdrawn = render(&r, &mut presenter);
    assert_eq!(frame_withdrawn, frame_empty, "withdrawing collected A must restore starting screen at once");
}

#[test]
fn three_queued_strokes_on_4000x4000_full_selection_upload_zero_pages_via_cpu() {
    let extent = [4000u32, 4000];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document([128; 2], "queued4k").scene(), [128; 2]) },
    );
    r.document_extent = extent;

    let rect = Selection::polygon(vec![
        Point { x: 2., y: 2. },
        Point { x: 3998., y: 2. },
        Point { x: 3998., y: 3998. },
        Point { x: 2., y: 3998. },
    ])
    .unwrap();
    let mut first_req = request(1430, rect, SelectionPaintMode::Subtract, 1.);
    first_req.dabs[0].center = Point { x: 1080., y: 1080. };
    first_req.dabs[0].radii = [24.; 2];
    let s0 = submit_and_receive(&mut r, first_req);
    r.set_selection_outline(Some(&s0)).unwrap();

    let mut enc = crate::submission::CommandEncoder::new(&r.device, &wgpu::CommandEncoderDescriptor { label: Some("look prev sim") });
    r.selection_clip.prepare_region(&r.device, &mut enc, extent, &Arc::new(s0.clone()), Some(PixelRect::new(0, 0, 256, 256))).unwrap();
    let _ = r.selection_clip.take_buffer();
    r.last_submission = enc.submit(&r.queue);

    let before = crate::test_support::PassCounts::snapshot();
    let mut cur = s0;
    for (idx, center) in [
        Point { x: 1600., y: 1600. },
        Point { x: 2100., y: 2100. },
        Point { x: 2600., y: 2600. },
    ]
    .into_iter()
    .enumerate()
    {
        let mut req = request(1431 + idx as u64, cur.clone(), SelectionPaintMode::Subtract, 1.);
        req.dabs[0].center = center;
        req.dabs[0].radii = [24.; 2];
        req.finish = true;
        assert!(self::paint(&mut r, &req).unwrap());
        let reply = crate::test_support::wait_until("queued 4k timed out", || r.take_selection_paint().ok_or(())).unwrap();
        assert!(reply.changed);
        let next = Selection::pixels(reply.pixels);
        if idx < 2 {
            let mut peek = request(1440 + idx as u64, next.clone(), SelectionPaintMode::Subtract, 1.);
            peek.dabs[0].center = Point { x: 3100. + idx as f32 * 256., y: 3100. };
            peek.dabs[0].radii = [12.; 2];
            peek.finish = false;
            assert!(self::paint(&mut r, &peek).unwrap());
            r.set_selection_outline(Some(&next)).unwrap();
            r.cancel_selection_paint();
        } else {
            r.set_selection_outline(Some(&next)).unwrap();
        }
        cur = next;
    }

    let counts = crate::test_support::PassCounts::snapshot().delta(before);
    assert_eq!(
        counts.selection_cpu_pages, 0,
        "three queued 4000^2 strokes must upload zero pages through CPU after first build, uploaded {}",
        counts.selection_cpu_pages
    );
    assert_eq!(value(&cur, 1600, 1600), 0);
    assert_eq!(value(&cur, 2100, 2100), 0);
    assert_eq!(value(&cur, 2600, 2600), 0);
    assert_eq!(value(&cur, 500, 500), 255);
}

#[test]
fn ram_dip_starting_after_submission_with_two_page_enclosure_still_completes() {
    use layer_core::{DeviceMemoryFacts, MemoryBudget, MemoryClass, MemoryFacts, MemoryOwnerKind as Kind, MemoryReport};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const MIB: u64 = 1024 * 1024;
    let facts_at = |avail: u64, free_commit: u64| MemoryFacts {
        total_bytes: Some(7939 * MIB),
        available_bytes: Some(avail),
        process_limit_bytes: Some(9250 * MIB + free_commit),
        process_used_bytes: Some(9250 * MIB),
        ..Default::default()
    };
    let budget = MemoryBudget::with_facts(facts_at(3340 * MIB, 1557 * MIB));
    let mut r = crate::memory::memory_tests::renderer_in_budget(
        Default::default(),
        DeviceMemoryFacts { budget_bytes: Some(3969 * MIB), unified: true, ..Default::default() },
        budget.clone(),
    )
    .unwrap();
    let wakes = Arc::new(AtomicUsize::new(0));
    let wakes_in = wakes.clone();
    r.set_preparation_wake(Arc::new(move || { wakes_in.fetch_add(1, Ordering::AcqRel); }));
    let other = budget.register_owner(Kind::Other, MemoryClass::Pinned, Some(budget.snapshot().devices[0].device));
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(paint_document([512, 256], "post-submit-dip").scene(), [512, 256]) },
    );
    r.document_extent = [512, 256];
    pollster::block_on(r.compilation.prepare_all(r.recipes.selection_paint.pipelines.iter().chain(r.selection_clip.pipelines()))).unwrap();

    let enclosed = Selection::polygon(vec![
        Point { x: 32., y: 32. },
        Point { x: 480., y: 32. },
        Point { x: 480., y: 200. },
        Point { x: 32., y: 200. },
    ])
    .unwrap();
    let mut ram_ms = 2_000u64;
    budget.update_ram(facts_at(900 * MIB, 0), ram_ms);
    budget.update_ram(facts_at(900 * MIB, 1350 * MIB), ram_ms + 1_000);
    ram_ms += 2_000;
    let braked = budget.ram_limit_bytes();
    let pinned = budget.snapshot().ram_pinned_bytes;
    let held = braked.saturating_sub(pinned).saturating_sub(96 * 1024);
    other.report(MemoryReport { ram_bytes: held, pinned_ram_bytes: held, ..Default::default() });
    budget.flush_reports();
    assert!(budget.import_headroom_bytes() > 64 * 1024 && budget.import_headroom_bytes() < 128 * 1024);

    let mut req = request(1450, Selection::empty(), SelectionPaintMode::Add, 1.);
    req.dabs.clear();
    req.enclosed = Some(Arc::new(enclosed.clone()));
    req.finish = true;
    assert!(r.paint_selection(&req).unwrap(), "stroke submits once and waits at readback admission");

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(reply) = r.take_selection_paint() {
            panic!("stroke must wait on temporary RAM dip instead of completing/refusing early: {:?}", reply.map(|ok| ok.changed));
        }
        if r.selection_paint_outstanding() == Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Residency)) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "capture never entered RAM dip wait");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(r.next_frame(), layer_render::FrameDemand::Wait, "waiting on RAM sample must not poll");

    let mut result = None;
    for _ in 0..2 {
        let before = wakes.load(Ordering::Acquire);
        budget.update_ram(facts_at(2750 * MIB, 1350 * MIB), ram_ms);
        ram_ms += 1_000;
        assert!(wakes.load(Ordering::Acquire) > before, "budget update must wake waiting capture");
        if let Some(reply) = r.take_selection_paint() {
            result = Some(reply);
            break;
        }
    }
    let reply = result.expect("capture must complete after 2 recovered RAM samples").expect("capture must succeed");
    assert!(reply.changed);
    let sel = Selection::pixels(reply.pixels);
    assert_eq!(value(&sel, 64, 100), 255, "left page of enclosed area");
    assert_eq!(value(&sel, 400, 100), 255, "right page of enclosed area");
    assert_eq!(value(&sel, 10, 10), 0, "outside enclosed area");

    let mut stuck = request(1451, Selection::empty(), SelectionPaintMode::Add, 1.);
    stuck.dabs.clear();
    stuck.enclosed = Some(Arc::new(enclosed));
    stuck.finish = true;
    other.report(MemoryReport::default());
    budget.flush_reports();
    budget.update_ram(facts_at(900 * MIB, 0), ram_ms);
    budget.update_ram(facts_at(900 * MIB, 1350 * MIB), ram_ms + 1_000);
    ram_ms += 2_000;
    let braked2 = budget.ram_limit_bytes();
    let pinned2 = budget.snapshot().ram_pinned_bytes;
    let held2 = braked2.saturating_sub(pinned2).saturating_sub(96 * 1024);
    other.report(MemoryReport { ram_bytes: held2, pinned_ram_bytes: held2, ..Default::default() });
    budget.flush_reports();
    assert!(r.paint_selection(&stuck).unwrap());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let _ = r.device.poll(wgpu::PollType::Poll);
        if let Some(reply) = r.take_selection_paint() {
            panic!("stuck capture must enter RAM wait before refusing, got {:?}", reply.map(|ok| ok.changed));
        }
        if r.selection_paint_outstanding() == Some(crate::frame_demand::Outstanding::Blocked(crate::frame_demand::Input::Residency)) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "second capture never entered RAM dip wait");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut refused = None;
    for _ in 0..3 {
        budget.update_ram(facts_at(900 * MIB, 1350 * MIB), ram_ms);
        ram_ms += 1_000;
        if let Some(reply) = r.take_selection_paint() {
            refused = Some(reply);
            break;
        }
    }
    assert_eq!(refused.expect("unrecovered dip must refuse within 3 reports").err(), Some(GpuRasterError::StrokeMemory));
}

#[test]
fn oversized_repeated_enclosure_returns_stroke_memory_not_size_overflow() {
    let mut r = limited_renderer(512 << 10);
    r.document_extent = [1024, 1024];
    let guide = layer_core::Symmetry {
        center: Point { x: 512., y: 512. },
        axis: Point { x: 0., y: -1. },
        mode: layer_core::SymmetryMode::Rotate,
        sections: 2,
    };
    let square = vec![
        Point { x: 112., y: 112. },
        Point { x: 144., y: 112. },
        Point { x: 144., y: 144. },
        Point { x: 112., y: 144. },
    ];
    let repeated = Selection::polygon(square).unwrap().repeated(guide);
    let mut req = request(1460, Selection::empty(), SelectionPaintMode::Add, 1.);
    req.dabs.clear();
    req.enclosed = Some(Arc::new(repeated));
    req.finish = true;
    assert_eq!(
        self::paint(&mut r, &req),
        Err(GpuRasterError::StrokeMemory),
        "oversized enclosure must return StrokeMemory, not SizeOverflow"
    );
}

#[test]
fn growing_paint_store_repaints_only_the_dab_region() {
    let extent = [512u32, 256];
    let full_area = u64::from(extent[0]) * u64::from(extent[1]);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "grow-store-damage");
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "grow store target").0;
    let reference_target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "grow store ref").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let mut ref_presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    let view = crate::test_support::view(extent);

    let mut req1 = request(1501, Selection::empty(), SelectionPaintMode::Add, 1.);
    req1.dabs[0].center = Point { x: 100., y: 100. };
    req1.dabs[0].radii = [14.; 2];
    assert!(self::paint(&mut r, &req1).unwrap());
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();

    let mut req2 = request(1501, Selection::empty(), SelectionPaintMode::Add, 1.);
    req2.dabs[0].center = Point { x: 360., y: 100. };
    req2.dabs[0].radii = [14.; 2];
    assert!(self::paint(&mut r, &req2).unwrap());
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
    let grown_damage = presenter.damage_area_pixels();

    pollster::block_on(ref_presenter.prepare(&r)).unwrap();
    ref_presenter.present(&r, &reference_target.create_view(&Default::default()), view, [1.; 4]).unwrap();
    assert_eq!(page_bytes(&r, &target), page_bytes(&r, &reference_target), "partial redraw after paint store growth must match fresh present");
    assert!(
        grown_damage < full_area / 8,
        "growing paint_pages must repaint only the dab's region, repainted {grown_damage} of {full_area} px"
    );
}

#[test]
fn twelve_mp_page_sized_area_finishes_in_batched_pieces_matching_reference_bytes() {
    let extent = [4000u32, 3000];
    let mut doc = paint_document(extent, "measure12mp");
    crate::layer_tests::placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, y| {
        let d = ((x as f32 - 2000.).hypot(y as f32 - 1500.)) / 1400.;
        if d < 1.0 { [140, 140, 140, 255] } else { [210, 210, 210, 255] }
    }));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let view_extent = [500u32, 375];
    let target = crate::create_target(&r.device, view_extent, wgpu::TextureFormat::Rgba8UnormSrgb, "12mp kept target").0;
    let fresh_target = crate::create_target(&r.device, view_extent, wgpu::TextureFormat::Rgba8UnormSrgb, "12mp fresh target").0;
    let mut presenter = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let mut fresh_presenter = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    let view = layer_render::ViewState {
        document_to_surface: [0.125, 0., 0., 0.125, 0., 0.],
        width_px: view_extent[0],
        height_px: view_extent[1],
    };

    let (gw, gh) = (192usize, 144usize);
    let mut cells_a = vec![0.0f32; gw * gh];
    let mut cells_b = vec![0.0f32; gw * gh];
    let mut marks = vec![0u8; gw * gh];
    for y in 0..gh {
        for x in 0..gw {
            let px = (x as f32 + 0.5) * (4000. / gw as f32);
            let py = (y as f32 + 0.5) * (3000. / gh as f32);
            let dist_a = 1200. - (px - 2000.).hypot(py - 1500.);
            let dist_b = 1420. - (px - 2000.).hypot(py - 1500.);
            cells_a[y * gw + x] = (dist_a * 0.1).clamp(-6., 6.);
            cells_b[y * gw + x] = (dist_b * 0.1).clamp(-6., 6.);
            if (px - 2000.).hypot(py - 1500.) < 180. {
                marks[y * gw + x] = 1;
            }
        }
    }
    let mut live_req = request(1510, Selection::empty(), SelectionPaintMode::Add, 1.);
    live_req.dabs[0].center = Point { x: 2000., y: 1500. };
    live_req.dabs[0].radii = [40.; 2];
    live_req.area = Some(Arc::new(layer_render::PaintArea { region: [0, 0, 4000, 3000], side: 768, cells: Arc::from(cells_a), settle: None }));
    assert!(self::paint(&mut r, &live_req).unwrap());
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();

    let mut fin_req = request(1510, Selection::empty(), SelectionPaintMode::Add, 1.);
    fin_req.dabs.clear();
    fin_req.area = Some(Arc::new(layer_render::PaintArea {
        region: [0, 0, 4000, 3000],
        side: 768,
        cells: Arc::from(cells_b),
        settle: Some(layer_render::PaintSettle {
            source: layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All },
            marks: Arc::from(marks),
            antialias: true,
        }),
    }));
    fin_req.finish = true;
    pollster::block_on(r.compilation.prepare_all(
        r.recipes.selection_paint.pipelines.iter()
            .chain(r.selection_clip.pipelines())
            .chain(object_network::edge_pipelines(&r.device).iter()),
    )).unwrap();
    let mut settle_steps = 0usize;
    let mut finish_steps = 0usize;
    let mut finish_bind_groups = 0u64;
    let mut finish_dispatches = 0u64;
    let mut checked_settle_frame = false;
    let mut checked_finish_frame = false;
    let check_kept_matches_fresh = |r: &WgpuRasterizer, presenter: &mut crate::ViewportPresenter, fresh_presenter: &mut crate::ViewportPresenter, label: &str, cursor_x: f32| {
        let seg = [layer_render::CursorSegment { from: [cursor_x, 180.0], to: [cursor_x, 194.0], distance: 0., marker: 2., scale: 1. }];
        presenter.set_cursor(&r.device, &seg, crate::OutputScale::ONE);
        fresh_presenter.set_cursor(&r.device, &seg, crate::OutputScale::ONE);
        pollster::block_on(presenter.prepare(r)).unwrap();
        presenter.present(r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        pollster::block_on(fresh_presenter.prepare(r)).unwrap();
        fresh_presenter.present(r, &fresh_target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        let kept = page_bytes(r, &target);
        let fresh = page_bytes(r, &fresh_target);
        assert_eq!(kept, fresh, "{label}: kept present must match fresh present without mixing A and B");
        let px = |x: u32, y: u32| -> [u8; 4] {
            let o = ((y * view_extent[0] + x) * 4) as usize;
            kept[o..o + 4].try_into().unwrap()
        };
        assert!(px(415, 187)[0] > px(415, 187)[1].saturating_add(15), "{label}: right lobe of B must show red tint on neutral background: {:?}", px(415, 187));
        assert!(px(85, 187)[0] > px(85, 187)[1].saturating_add(15), "{label}: left lobe of B must show red tint on neutral background: {:?}", px(85, 187));
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        assert!(std::time::Instant::now() < deadline, "12mp settle timed out");
        let in_finish = r.selection_painter.as_ref().and_then(|p| p.active.as_ref()).is_some_and(|a| a.settle_reserved_bytes().is_none()) && settle_steps > 0;
        let before = crate::test_support::PassCounts::snapshot();
        let done = r.paint_selection(&fin_req).unwrap();
        let counts = crate::test_support::PassCounts::snapshot().delta(before);
        let now_in_finish = r.selection_painter.as_ref().and_then(|p| p.active.as_ref()).is_some_and(|a| a.settle_reserved_bytes().is_none());
        if in_finish || now_in_finish {
            finish_steps += 1;
            finish_bind_groups += counts.bind_groups;
            finish_dispatches += counts.selection_paint_dispatches;
            if !done && !checked_finish_frame {
                check_kept_matches_fresh(&r, &mut presenter, &mut fresh_presenter, "mid finish", 85.0);
                checked_finish_frame = true;
            }
        } else {
            settle_steps += 1;
            if !done && !checked_settle_frame {
                check_kept_matches_fresh(&r, &mut presenter, &mut fresh_presenter, "mid settle", 415.0);
                checked_settle_frame = true;
            }
        }
        if done { break; }
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let pages_written = (r.selection_painter.as_ref().unwrap().pending_readback_bytes().saturating_sub(32)) / (32 + layer_core::SELECTION_PAGE_WORDS as u64 * 4);
    let reply = crate::test_support::wait_until("12mp capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    let mut hash = 14695981039346656037u64;
    for &w in reply.pixels.words().iter() {
        hash ^= u64::from(w);
        hash = hash.wrapping_mul(1099511628211);
    }
    let paged_count = reply.pixels.paged_parts().map_or(0, |(_, p)| p.len());
    assert!(reply.changed);
    assert_eq!(pages_written, 192);
    assert!(checked_settle_frame && checked_finish_frame && finish_steps >= 2, "12 MP finish must yield in multiple pieces (steps={finish_steps})");
    assert!(finish_bind_groups <= 48, "12 MP finish bind groups must be batched (got {finish_bind_groups}, baseline was 384)");
    assert!(finish_dispatches <= 48, "12 MP finish dispatches must be batched (got {finish_dispatches}, baseline was 384)");
    assert_eq!(paged_count, 118);
    assert_eq!(hash, 0x17b3a073974cc31e, "12 MP chunked batched finish must match pinned mask bytes");
}

#[test]
fn live_area_presented_pixels_match_cpu_rule_across_modes_selections_and_zoom() {
    let extent = [256u32, 256];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut r_ref = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "live-area-cpu-match");
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    crate::test_support::submit_settled(&mut r_ref, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let overlay_tint = layer_render::SelectionOverlay { active: true, editing: None, color: [1., 0., 0., 0.6], protected: false, saved_protected: false };
    let overlay_outline = layer_render::SelectionOverlay { active: false, editing: None, color: [1., 0., 0., 0.6], protected: false, saved_protected: false };

    let mut base_words = vec![0u32; (extent[0] / 4 * extent[1]) as usize];
    for y in 0..extent[1] {
        for x in 0..extent[0] {
            let v: u8 = if x < 128 { if y < 128 { 255 } else { 100 } } else if y < 128 { 0 } else { 180 };
            base_words[(y * (extent[0] / 4) + x / 4) as usize] |= u32::from(v) << ((x % 4) * 8);
        }
    }
    let earlier_pixels = Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], base_words).unwrap());
    let earlier = Selection::pixels(earlier_pixels.clone());
    let earlier_inv = Selection { inverted: true, ..earlier.clone() };
    let empty_inv = Selection::full();

    let region = [32u32, 24, 192, 192];
    let [vw, vh] = [48u32, 48];
    let mut cells = Vec::with_capacity((vw * vh) as usize);
    for cy in 0..vh {
        let py = region[1] as f32 + (cy as f32 + 0.5) * (region[3] as f32 / vh as f32);
        for cx in 0..vw {
            let px = region[0] as f32 + (cx as f32 + 0.5) * (region[2] as f32 / vw as f32);
            cells.push(58.0 - (px - 128.0).hypot(py - 120.0));
        }
    }
    let area = Arc::new(layer_render::PaintArea { region, side: 192, cells: Arc::from(cells.clone()), settle: None });

    let cpu_paint_area = |px: f32, py: f32| -> f32 {
        let (qx, qy) = (px - region[0] as f32, py - region[1] as f32);
        if qx < 0. || qy < 0. || qx >= region[2] as f32 || qy >= region[3] as f32 { return 0.; }
        let (sx, sy) = (vw as f32 / region[2] as f32, vh as f32 / region[3] as f32);
        let (fx, fy) = (qx * sx - 0.5, qy * sy - 0.5);
        let (ix, iy) = (fx.floor() as i32, fy.floor() as i32);
        let (tx, ty) = (fx - ix as f32, fy - iy as f32);
        let (x0, x1) = (ix.clamp(0, vw as i32 - 1) as usize, (ix + 1).clamp(0, vw as i32 - 1) as usize);
        let (y0, y1) = (iy.clamp(0, vh as i32 - 1) as usize, (iy + 1).clamp(0, vh as i32 - 1) as usize);
        let v00 = cells[y0 * vw as usize + x0];
        let v10 = cells[y0 * vw as usize + x1];
        let v01 = cells[y1 * vw as usize + x0];
        let v11 = cells[y1 * vw as usize + x1];
        let g = (v00 + (v10 - v00) * tx) * (1. - ty) + (v01 + (v11 - v01) * tx) * ty;
        let gx = ((v10 - v00) + ((v11 - v01) - (v10 - v00)) * ty) * sx;
        let gy = ((v01 - v00) + ((v11 - v10) - (v01 - v00)) * tx) * sy;
        let grad = gx.hypot(gy);
        if grad > 1e-5 { (0.5 + g / grad).clamp(0., 1.) } else if g > 0. { 1. } else { 0. }
    };
    let cpu_result_selection = |before: &Selection, mode: SelectionPaintMode, opacity: f32, gray: f32| -> Selection {
        let mut words = vec![0u32; (extent[0] / 4 * extent[1]) as usize];
        for y in 0..extent[1] {
            for x in 0..extent[0] {
                let mut base = match &before.shape {
                    layer_core::SelectionShape::Pixels(p) => ((p.words()[(y * (extent[0] / 4) + x / 4) as usize] >> ((x % 4) * 8)) & 255) as f32 / 255.,
                    _ => 0.,
                };
                if before.inverted { base = 1. - base; }
                let a = cpu_paint_area(x as f32 + 0.5, y as f32 + 0.5);
                let out = match mode {
                    SelectionPaintMode::Add => base + (1. - base) * a * opacity,
                    SelectionPaintMode::Subtract => base * (1. - a * opacity),
                    SelectionPaintMode::Gray => base + (gray - base) * a * opacity,
                };
                let byte = (out.clamp(0., 1.) * 255.).round_ties_even() as u32;
                words[(y * (extent[0] / 4) + x / 4) as usize] |= byte << ((x % 4) * 8);
            }
        }
        Selection::pixels(Arc::new(layer_core::SelectionPixels::bytes(extent, [0, 0, extent[0], extent[1]], words).unwrap()))
    };

    let target_full = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "cpu match full").0;
    let ref_full = crate::create_target(&r_ref.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "cpu match ref full").0;
    let target_half = crate::create_target(&r.device, [128, 128], wgpu::TextureFormat::Rgba8UnormSrgb, "cpu match half").0;
    let ref_half = crate::create_target(&r_ref.device, [128, 128], wgpu::TextureFormat::Rgba8UnormSrgb, "cpu match ref half").0;
    let mut p_live = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    let mut p_ref = crate::ViewportPresenter::for_surface(&r_ref, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    let view_1x = crate::test_support::view(extent);
    let view_half = layer_render::ViewState { document_to_surface: [0.5, 0., 0., 0.5, 0., 0.], width_px: 128, height_px: 128 };
    let angle = 0.45f32;
    let (ca, sa) = (angle.cos(), angle.sin());
    let view_rot = layer_render::ViewState {
        document_to_surface: [ca, sa, -sa, ca, 128. - 128. * ca + 128. * sa, 128. - 128. * sa - 128. * ca],
        width_px: extent[0],
        height_px: extent[1],
    };

    let mut stroke_id = 1600u64;
    for (mode, opacity, gray) in [
        (SelectionPaintMode::Add, 0.75, 0.35),
        (SelectionPaintMode::Subtract, 0.75, 0.35),
        (SelectionPaintMode::Gray, 0.8, 0.35),
    ] {
        for (label, before) in [
            ("empty", Selection::empty()),
            ("empty_inv", empty_inv.clone()),
            ("earlier", earlier.clone()),
            ("earlier_inv", earlier_inv.clone()),
        ] {
            stroke_id += 1;
            let expected = cpu_result_selection(&before, mode, opacity, gray);
            r_ref.set_selection_outline(Some(&expected)).unwrap();
            let mut req = request(stroke_id, before.clone(), mode, opacity);
            req.gray = gray;
            req.dabs.clear();
            req.area = Some(area.clone());
            assert!(self::paint(&mut r, &req).unwrap());

            for (ov_name, overlay) in [("tint", overlay_tint), ("outline", overlay_outline)] {
                r.set_selection_overlay(Some(overlay));
                r_ref.set_selection_overlay(Some(overlay));
                for (v_name, view, t_live, t_ref) in [
                    ("1x", view_1x, &target_full, &ref_full),
                    ("0.5x", view_half, &target_half, &ref_half),
                    ("rot", view_rot, &target_full, &ref_full),
                ] {
                    pollster::block_on(p_live.prepare(&r)).unwrap();
                    p_live.present(&r, &t_live.create_view(&Default::default()), view, [1.; 4]).unwrap();
                    pollster::block_on(p_ref.prepare(&r_ref)).unwrap();
                    p_ref.present(&r_ref, &t_ref.create_view(&Default::default()), view, [1.; 4]).unwrap();
                    let got = page_bytes(&r, t_live);
                    let want = page_bytes(&r_ref, t_ref);
                    assert_eq!(got, want, "mode={mode:?} before={label} overlay={ov_name} view={v_name} mismatch");
                }
            }
        }
    }

    r.set_selection_overlay(Some(overlay_tint));
    let mut dab_req = request(1685, Selection::empty(), SelectionPaintMode::Add, 1.0);
    dab_req.dabs[0].center = Point { x: 40., y: 120. };
    dab_req.dabs[0].radii = [16.; 2];
    dab_req.dabs[0].flow = 0.5;
    dab_req.area = Some(area.clone());
    assert!(self::paint(&mut r, &dab_req).unwrap());
    pollster::block_on(p_live.prepare(&r)).unwrap();
    p_live.present(&r, &target_full.create_view(&Default::default()), view_1x, [1.; 4]).unwrap();
    let combo = page_bytes(&r, &target_full);
    let green_at = |buf: &[u8], x: u32, y: u32| buf[((y * extent[0] + x) * 4 + 1) as usize];
    assert!(green_at(&combo, 40, 120) < green_at(&combo, 10, 10), "dab outside area must remain tinted");
    assert!(green_at(&combo, 128, 120) < green_at(&combo, 40, 120), "full live area must beat 0.5 dab");

    r.cancel_selection_paint();
    r.set_selection_outline(None).unwrap();
    pollster::block_on(p_live.prepare(&r)).unwrap();
    p_live.present(&r, &target_full.create_view(&Default::default()), view_1x, [1.; 4]).unwrap();
    let clean_screen = page_bytes(&r, &target_full);

    let mut esc_req = request(1690, Selection::empty(), SelectionPaintMode::Add, 1.);
    esc_req.dabs.clear();
    esc_req.area = Some(area.clone());
    assert!(self::paint(&mut r, &esc_req).unwrap());
    pollster::block_on(p_live.prepare(&r)).unwrap();
    p_live.present(&r, &target_full.create_view(&Default::default()), view_1x, [1.; 4]).unwrap();
    assert_ne!(page_bytes(&r, &target_full), clean_screen, "live area must be visible before Escape");
    r.cancel_selection_paint();
    pollster::block_on(p_live.prepare(&r)).unwrap();
    p_live.present(&r, &target_full.create_view(&Default::default()), view_1x, [1.; 4]).unwrap();
    assert_eq!(page_bytes(&r, &target_full), clean_screen, "Escape must leave nothing on screen");

    let mut refused_live = request(1691, Selection::empty(), SelectionPaintMode::Add, 1.);
    refused_live.dabs.clear();
    refused_live.area = Some(area);
    assert!(self::paint(&mut r, &refused_live).unwrap());
    pollster::block_on(p_live.prepare(&r)).unwrap();
    p_live.present(&r, &target_full.create_view(&Default::default()), view_1x, [1.; 4]).unwrap();
    assert_ne!(page_bytes(&r, &target_full), clean_screen, "live area must be visible before refusal");
    let mut bad_finish = refused_live;
    bad_finish.area = Some(Arc::new(layer_render::PaintArea { region: [0, 0, 9999, 9999], side: 64, cells: Arc::from(vec![1.0; 16 * 16]), settle: None }));
    assert_eq!(self::paint(&mut r, &bad_finish), Err(GpuRasterError::InvalidExtent));
    pollster::block_on(p_live.prepare(&r)).unwrap();
    p_live.present(&r, &target_full.create_view(&Default::default()), view_1x, [1.; 4]).unwrap();
    assert_eq!(page_bytes(&r, &target_full), clean_screen, "refused stroke must leave nothing on screen");
}

#[test]
fn live_area_dab_writes_only_dab_pages_and_single_cell_change_repaints_its_box() {
    let extent = [1024u32, 1024];
    let full_area = u64::from(extent[0]) * u64::from(extent[1]);
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "live-area-damage");
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "live area dmg target").0;
    let ref_target = crate::create_target(&r.device, extent, wgpu::TextureFormat::Rgba8UnormSrgb, "live area dmg ref").0;
    let mut presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let mut ref_presenter = crate::ViewportPresenter::for_surface(
        &r,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        crate::SdrSurfaceColor::Srgb,
    )
    .unwrap();
    let view = crate::test_support::view(extent);

    let mut cells = vec![-6.0f32; 64 * 64];
    for y in 20..40 {
        for x in 20..40 {
            cells[y * 64 + x] = 6.0;
        }
    }
    let area1 = Arc::new(layer_render::PaintArea {
        region: [0, 0, 1024, 1024],
        side: 256,
        cells: Arc::from(cells.clone()),
        settle: None,
    });
    let mut req1 = request(1520, Selection::empty(), SelectionPaintMode::Add, 1.);
    req1.dabs[0].center = Point { x: 100., y: 100. };
    req1.dabs[0].radii = [12.; 2];
    req1.area = Some(area1);
    let before1 = crate::test_support::PassCounts::snapshot();
    assert!(self::paint(&mut r, &req1).unwrap());
    let c1 = crate::test_support::PassCounts::snapshot().delta(before1);
    assert_eq!(c1.selection_paint_dispatches, 1, "dab inside 1024^2 live area must write only its own 1 page");
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();

    cells[48 * 64 + 48] = 6.0;
    let area2 = Arc::new(layer_render::PaintArea {
        region: [0, 0, 1024, 1024],
        side: 256,
        cells: Arc::from(cells),
        settle: None,
    });
    let mut req2 = request(1520, Selection::empty(), SelectionPaintMode::Add, 1.);
    req2.dabs.clear();
    req2.area = Some(area2);
    let before2 = crate::test_support::PassCounts::snapshot();
    assert!(self::paint(&mut r, &req2).unwrap());
    let c2 = crate::test_support::PassCounts::snapshot().delta(before2);
    assert_eq!(c2.selection_paint_dispatches, 0, "live area cell update with no dabs must dispatch 0 compute passes");
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
    let dmg = presenter.damage_area_pixels();
    pollster::block_on(ref_presenter.prepare(&r)).unwrap();
    ref_presenter.present(&r, &ref_target.create_view(&Default::default()), view, [1.; 4]).unwrap();
    assert_eq!(page_bytes(&r, &target), page_bytes(&r, &ref_target), "single-cell area damage must match fresh present");
    assert!(
        dmg > 0 && dmg <= 64 * 64,
        "changing one 16x16 cell must repaint only its widened cell box (<= 4096 px), repainted {dmg} of {full_area} px"
    );
}

#[test]
fn preview_map_grows_once_to_max_area_cells_across_looks() {
    let extent = [1024u32, 1024];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "preview-map-grow-once");
    crate::test_support::submit_settled(
        &mut r,
        FramePacket { reset_layers: true, ..packet(doc.scene(), extent) },
    );
    let mut dab_req = request(1710, Selection::empty(), SelectionPaintMode::Add, 1.);
    dab_req.dabs[0].center = Point { x: 100., y: 100. };
    dab_req.dabs[0].radii = [12.; 2];
    assert!(self::paint(&mut r, &dab_req).unwrap());

    let mut tex_first_area = None;
    for side in [256u32, 384, 768] {
        let grid = (side / 4) as usize;
        let area = Arc::new(layer_render::PaintArea {
            region: [0, 0, 1024, 1024],
            side,
            cells: Arc::from(vec![2.0f32; grid * grid]),
            settle: None,
        });
        let mut req = request(1710, Selection::empty(), SelectionPaintMode::Add, 1.);
        req.dabs.clear();
        req.area = Some(area);
        assert!(self::paint(&mut r, &req).unwrap());
        let tex = r.selection_painter.as_ref().unwrap().active.as_ref().unwrap().preview_map_view.texture().clone();
        let size = tex.size();
        assert!(
            size.width >= 192 && size.height >= 4 + 1 + 192,
            "side={side}: preview_map must size to 192 cells on the first area, got {}x{}",
            size.width,
            size.height
        );
        if let Some(first) = &tex_first_area {
            assert_eq!(&tex, first, "side={side}: preview_map must not recreate across 256, 384, 768 looks");
        } else {
            tex_first_area = Some(tex);
        }
    }
}

#[test]
fn filling_selected_mask_shows_no_holes_between_finish_pieces() {
    let extent = [2048u32, 2048];
    let doc = paint_document(extent, "fill-mask-no-holes");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    pollster::block_on(r.compilation.prepare_all(
        r.recipes.selection_paint.pipelines.iter().chain(r.selection_clip.pipelines()),
    )).unwrap();
    let full = Selection::full();
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    r.set_selection_outline(Some(&full)).unwrap();
    let view_extent = [256u32, 256];
    let target = crate::create_target(&r.device, view_extent, wgpu::TextureFormat::Rgba8UnormSrgb, "fill mask mid target").0;
    let mut presenter = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    let view = layer_render::ViewState {
        document_to_surface: [0.125, 0., 0., 0.125, 0., 0.],
        width_px: view_extent[0],
        height_px: view_extent[1],
    };
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
    let before_frame = page_bytes(&r, &target);

    let mut req = request(1720, full.clone(), SelectionPaintMode::Gray, 1.);
    req.gray = 1.0;
    req.dabs.clear();
    req.enclosed = Some(Arc::new(full));
    req.finish = true;

    let first_done = r.paint_selection(&req).unwrap();
    assert!(!first_done, "2048x2048 fill (64 pages) must take multiple finish pieces");
    pollster::block_on(presenter.prepare(&r)).unwrap();
    presenter.present(&r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
    let mid_frame = page_bytes(&r, &target);
    let px = |buf: &[u8], x: u32, y: u32| -> [u8; 4] {
        let o = ((y * view_extent[0] + x) * 4) as usize;
        buf[o..o + 4].try_into().unwrap()
    };
    assert!(
        px(&before_frame, 237, 237)[0] > px(&before_frame, 237, 237)[1],
        "before_frame must show the red overlay on the selected mask"
    );
    assert_eq!(
        px(&mid_frame, 237, 237),
        px(&before_frame, 237, 237),
        "present between finish pieces on a full mask must show no hole at (1900, 1900)"
    );
    assert_eq!(mid_frame, before_frame);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !r.paint_selection(&req).unwrap() {
        assert!(std::time::Instant::now() < deadline, "fill finish timed out");
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let reply = crate::test_support::wait_until("fill capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(!reply.changed);
}

#[test]
fn area_settle_recovers_after_source_reclaim_and_refuses_impossible_tile_letting_next_stroke_run() {
    let extent = [512u32, 512];
    let mut doc = paint_document(extent, "settle-tile-refusal");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let _ = r.device.wait_queue();
    crate::layer_tests::placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, y| {
        if (x as f32 - 256.).hypot(y as f32 - 256.) < 140. { [210, 60, 40, 255] } else { [240, 240, 240, 255] }
    }));
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let (gw, gh) = (64usize, 64usize);
    let mut cells = vec![0.0f32; gw * gh];
    let mut marks = vec![0u8; gw * gh];
    for y in 0..gh {
        for x in 0..gw {
            let px = (x as f32 + 0.5) * 8.;
            let py = (y as f32 + 0.5) * 8.;
            cells[y * gw + x] = ((140. - (px - 256.).hypot(py - 256.)) * 0.1).clamp(-6., 6.);
            if (px - 256.).hypot(py - 256.) < 40. { marks[y * gw + x] = 1; }
        }
    }
    let make_fin = |id: u64| {
        let mut req = request(id, Selection::empty(), SelectionPaintMode::Add, 1.);
        req.dabs.clear();
        req.area = Some(Arc::new(layer_render::PaintArea {
            region: [0, 0, extent[0], extent[1]],
            side: 256,
            cells: Arc::from(cells.clone()),
            settle: Some(layer_render::PaintSettle { source: source.clone(), marks: Arc::from(marks.clone()), antialias: true }),
        }));
        req.finish = true;
        req
    };
    pollster::block_on(r.compilation.prepare_all(
        r.recipes.selection_paint.pipelines.iter()
            .chain(r.selection_clip.pipelines())
            .chain(object_network::edge_pipelines(&r.device).iter()),
    )).unwrap();

    let orig_limit = r.scene_tiers.display.limit();
    let used = r.scene_tiers.display.used();
    r.scene_tiers.display.set_limit(used, 0);
    let req_a = make_fin(1730);
    let mut refused = None;
    for _ in 0..128 {
        match r.paint_selection(&req_a) {
            Ok(true) => panic!("impossible source tile must not succeed under zero headroom"),
            Ok(false) => {
                let _ = r.device.poll(wgpu::PollType::Poll);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(err) => { refused = Some(err); break; }
        }
    }
    assert_eq!(
        refused,
        Some(GpuRasterError::StrokeMemory),
        "permanently refused source tile in AreaSettle must retire stroke A with StrokeMemory"
    );

    let hold = r.scene_tiers.display.charge(2 * 1024 * 1024);
    r.scene_tiers.display.set_limit(r.scene_tiers.display.used(), 0);
    let req_b = make_fin(1731);
    let mut parked_once = false;
    let mut finished_b = false;
    for step in 0..256 {
        if step == 8 {
            drop(hold);
            r.scene_tiers.display.set_limit(orig_limit, 0);
            let req_b2 = make_fin(1732);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            while !r.paint_selection(&req_b2).unwrap() {
                assert!(std::time::Instant::now() < deadline, "stroke B after recovery timed out");
                let _ = r.device.poll(wgpu::PollType::Poll);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            let reply_b = crate::test_support::wait_until("stroke B capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
            assert!(reply_b.changed);
            finished_b = true;
            break;
        }
        match r.paint_selection(&req_b) {
            Ok(false) => {
                if !r.selection_paint_step_runnable() { parked_once = true; }
                let _ = r.device.poll(wgpu::PollType::Poll);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(GpuRasterError::StrokeMemory) => {
                parked_once = true;
                drop(hold);
                r.scene_tiers.display.set_limit(orig_limit, 0);
                let req_b2 = make_fin(1732);
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
                while !r.paint_selection(&req_b2).unwrap() {
                    assert!(std::time::Instant::now() < deadline, "stroke B after refusal timed out");
                    let _ = r.device.poll(wgpu::PollType::Poll);
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                let reply_b = crate::test_support::wait_until("stroke B capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
                assert!(reply_b.changed);
                finished_b = true;
                break;
            }
            other => panic!("unexpected result while display tier held: {other:?}"),
        }
    }
    assert!(parked_once && finished_b);

    let mut doc_rec = paint_document(extent, "settle-tile-recover");
    crate::layer_tests::placement::set_source(&mut doc_rec, layer_core::color::source::rgba8_source(extent, |x, y| {
        if (x as f32 - 256.).hypot(y as f32 - 256.) < 140. { [210, 60, 40, 255] } else { [240, 240, 240, 255] }
    }));
    let rec_source = layer_render::RegionSource::Scene { snapshot: doc_rec.snapshot(), scope: SceneScope::All };
    let mut rec_req = request(1733, Selection::empty(), SelectionPaintMode::Add, 1.);
    rec_req.dabs.clear();
    rec_req.area = Some(Arc::new(layer_render::PaintArea {
        region: [0, 0, extent[0], extent[1]],
        side: 256,
        cells: Arc::from(cells),
        settle: Some(layer_render::PaintSettle { source: rec_source, marks: Arc::from(marks), antialias: true }),
    }));
    rec_req.finish = true;
    let extra_used = r.scene_tiers.display.used();
    let victim = r.scene_tiers.display.charge(8 * 1024 * 1024);
    let retire_hold = r.scene_tiers.display.heap().retire();
    r.scene_tiers.display.set_limit(extra_used + 8 * 1024 * 1024, 0);
    let mut saw_residency_block = false;
    let mut held = Some((victim, retire_hold));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        assert!(std::time::Instant::now() < deadline, "recovering tile timed out");
        if r.paint_selection(&rec_req).unwrap() {
            break;
        }
        if r.selection_paint_outstanding() == Some(frame_demand::Outstanding::Blocked(frame_demand::Input::Residency))
            && let Some((v, h)) = held.take()
        {
            saw_residency_block = true;
            drop(v);
            drop(h);
            r.scene_tiers.display.set_limit(orig_limit, 0);
        }
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let reply_rec = crate::test_support::wait_until("recovering capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(saw_residency_block, "same request must reach Blocked(Residency) at SampleRgb before freeing room");
    assert!(reply_rec.changed);
}

#[test]
fn oversized_area_settle_refuses_as_memory_preserving_selection_and_letting_short_stroke_succeed() {
    let mut r = limited_renderer(4 << 20);
    let extent = [2048u32, 2048];
    let mut doc = paint_document(extent, "oversized-settle");
    crate::layer_tests::placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, y| {
        if x < 1024 && y < 1024 { [210, 60, 40, 255] } else { [240, 240, 240, 255] }
    }));
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), [256, 256]) });
    r.document_extent = extent;
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let mut pages = std::collections::BTreeMap::new();
    pages.insert([0u32, 0], (Arc::from(vec![u32::MAX; layer_core::SELECTION_PAGE_WORDS]), [0, 0, 256, 256]));
    let old_sel = Selection::pixels(Arc::new(
        layer_core::SelectionPixels::from_pages(extent, layer_core::SelectionPageBase::Uniform(0), pages).unwrap(),
    ));
    let mut big_req = request(1740, old_sel.clone(), SelectionPaintMode::Add, 1.);
    big_req.dabs.clear();
    big_req.area = Some(Arc::new(layer_render::PaintArea {
        region: [0, 0, extent[0], extent[1]],
        side: 256,
        cells: Arc::from(vec![6.0f32; 64 * 64]),
        settle: Some(layer_render::PaintSettle { source: source.clone(), marks: Arc::from(vec![1u8; 64 * 64]), antialias: true }),
    }));
    big_req.finish = true;
    pollster::block_on(
        r.compilation.prepare_all(
            r.recipes
                .selection_paint
                .pipelines
                .iter()
                .chain(r.selection_clip.pipelines())
                .chain(crate::object_network::edge_pipelines(&r.device).iter()),
        ),
    )
    .unwrap();
    assert_eq!(
        r.paint_selection(&big_req),
        Err(GpuRasterError::StrokeMemory),
        "oversized AreaSettle must refuse as StrokeMemory, not ExtentUnsupported"
    );

    let mut short_req = request(1741, old_sel, SelectionPaintMode::Add, 1.);
    short_req.dabs.clear();
    short_req.area = Some(Arc::new(layer_render::PaintArea {
        region: [256, 0, 256, 256],
        side: 256,
        cells: Arc::from(vec![6.0f32; 64 * 64]),
        settle: Some(layer_render::PaintSettle { source, marks: Arc::from(vec![1u8; 64 * 64]), antialias: true }),
    }));
    short_req.finish = true;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !r.paint_selection(&short_req).unwrap() {
        assert!(std::time::Instant::now() < deadline, "short stroke B timed out");
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let reply = crate::test_support::wait_until("short stroke B capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(reply.changed);
    let after = Selection::pixels(reply.pixels);
    assert_eq!(value(&after, 128, 128), 255, "old selection must survive");
    assert_eq!(value(&after, 384, 128), 255, "short stroke B must add to the selection");
}

#[test]
fn live_area_antialias_halo_and_same_id_restart_kept_present_match_fresh() {
    let extent = [320u32, 320];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "live-area-halo");
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    r.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let view_extent = [1280u32, 1280];
    let target = crate::create_target(&r.device, view_extent, wgpu::TextureFormat::Rgba8UnormSrgb, "halo kept").0;
    let fresh_target = crate::create_target(&r.device, view_extent, wgpu::TextureFormat::Rgba8UnormSrgb, "halo fresh").0;
    let mut presenter = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    presenter.set_target_retention(crate::TargetRetention::Kept);
    let mut fresh_presenter = crate::ViewportPresenter::for_surface(&r, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    let view = layer_render::ViewState {
        document_to_surface: [4., 0., 0., 4., 0., 0.],
        width_px: view_extent[0],
        height_px: view_extent[1],
    };
    let present_both = |r: &WgpuRasterizer, p: &mut crate::ViewportPresenter, fp: &mut crate::ViewportPresenter, label: &str| {
        pollster::block_on(p.prepare(r)).unwrap();
        p.present(r, &target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        pollster::block_on(fp.prepare(r)).unwrap();
        fp.present(r, &fresh_target.create_view(&Default::default()), view, [1.; 4]).unwrap();
        let kept = page_bytes(r, &target);
        let fresh = page_bytes(r, &fresh_target);
        assert!(kept == fresh, "{label}: kept present must match fresh present");
        kept
    };

    let mut req0 = request(1760, Selection::empty(), SelectionPaintMode::Add, 1.);
    req0.dabs[0].center = Point { x: 160., y: 160. };
    req0.dabs[0].radii = [12.; 2];
    assert!(self::paint(&mut r, &req0).unwrap());
    present_both(&r, &mut presenter, &mut fresh_presenter, "initial dab");

    let mut cells = vec![-8.0f32; 64 * 64];
    for y in 24..=40 {
        for x in 24..=40 {
            cells[y * 64 + x] = 6.0;
        }
    }
    for y in 32..=33 {
        cells[y * 64 + 41] = -0.1;
        cells[y * 64 + 42] = -0.1;
    }
    let mut req1 = request(1760, Selection::empty(), SelectionPaintMode::Add, 1.);
    req1.dabs.clear();
    req1.area = Some(Arc::new(layer_render::PaintArea {
        region: [0, 0, 320, 320],
        side: 256,
        cells: Arc::from(cells),
        settle: None,
    }));
    assert!(self::paint(&mut r, &req1).unwrap());
    let appeared = present_both(&r, &mut presenter, &mut fresh_presenter, "halo appear");
    let px = |buf: &[u8], sx: u32, sy: u32| -> [u8; 4] {
        let o = ((sy * view_extent[0] + sx) * 4) as usize;
        buf[o..o + 4].try_into().unwrap()
    };
    assert!(
        px(&appeared, 849, 649)[0] > px(&appeared, 849, 649)[1].saturating_add(15),
        "document pixel (212, 162) two cells beyond positive block must be tinted: {:?}",
        px(&appeared, 849, 649)
    );

    let mut tight_cells = vec![-8.0f32; 64 * 64];
    for y in 28..=36 {
        for x in 28..=36 {
            tight_cells[y * 64 + x] = 6.0;
        }
    }
    let mut req2 = request(1760, Selection::empty(), SelectionPaintMode::Add, 1.);
    req2.dabs.clear();
    req2.area = Some(Arc::new(layer_render::PaintArea {
        region: [16, 16, 256, 256],
        side: 256,
        cells: Arc::from(tight_cells),
        settle: None,
    }));
    assert!(self::paint(&mut r, &req2).unwrap());
    present_both(&r, &mut presenter, &mut fresh_presenter, "halo grid change");

    let mut req3 = request(1760, Selection::empty(), SelectionPaintMode::Add, 1.);
    req3.dabs.clear();
    req3.area = None;
    assert!(self::paint(&mut r, &req3).unwrap());
    present_both(&r, &mut presenter, &mut fresh_presenter, "halo clear");

    let mut req4 = request(1761, Selection::empty(), SelectionPaintMode::Add, 1.);
    req4.dabs[0].center = Point { x: 162., y: 162. };
    req4.dabs[0].radii = [16.; 2];
    assert!(self::paint(&mut r, &req4).unwrap());
    present_both(&r, &mut presenter, &mut fresh_presenter, "partial cell dab");

    let mut partial_cells = vec![-8.0f32; 64 * 64];
    for y in 30..=34 {
        for x in 30..=34 {
            partial_cells[y * 64 + x] = 6.0;
        }
    }
    for y in 32..=33 {
        for x in 35..=37 {
            partial_cells[y * 64 + x] = -0.1;
        }
    }
    let mut req5 = request(1761, Selection::empty(), SelectionPaintMode::Add, 1.);
    req5.dabs.clear();
    req5.area = Some(Arc::new(layer_render::PaintArea {
        region: [0, 0, 320, 320],
        side: 256,
        cells: Arc::from(partial_cells),
        settle: None,
    }));
    assert!(self::paint(&mut r, &req5).unwrap());
    let partial_appeared = present_both(&r, &mut presenter, &mut fresh_presenter, "partial cell halo appear");
    assert!(
        px(&partial_appeared, 749, 649)[0] > px(&partial_appeared, 749, 649)[1].saturating_add(15),
        "surface pixel (749, 649) three cells beyond positive block must be tinted: {:?}",
        px(&partial_appeared, 749, 649)
    );

    let mut req6 = request(1761, Selection::empty(), SelectionPaintMode::Add, 1.);
    req6.dabs.clear();
    req6.area = None;
    assert!(self::paint(&mut r, &req6).unwrap());
    present_both(&r, &mut presenter, &mut fresh_presenter, "partial cell halo clear");

    let wide = [5120u32, 1024];
    let mut r2 = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc2 = paint_document(wide, "taper-restart");
    crate::test_support::submit_settled(&mut r2, FramePacket { reset_layers: true, ..packet(doc2.scene(), wide) });
    r2.set_selection_overlay(Some(layer_render::SelectionOverlay {
        active: true,
        editing: None,
        color: [1., 0., 0., 0.5],
        protected: false,
        saved_protected: false,
    }));
    let base_pixels = Arc::new(layer_core::SelectionPixels::from_pages(wide, layer_core::SelectionPageBase::Uniform(0), std::collections::BTreeMap::new()).unwrap());
    let base_sel = Selection::pixels(base_pixels);
    let view_w = [640u32, 128];
    let t2 = crate::create_target(&r2.device, view_w, wgpu::TextureFormat::Rgba8UnormSrgb, "restart kept").0;
    let ft2 = crate::create_target(&r2.device, view_w, wgpu::TextureFormat::Rgba8UnormSrgb, "restart fresh").0;
    let mut p2 = crate::ViewportPresenter::for_surface(&r2, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    p2.set_target_retention(crate::TargetRetention::Kept);
    let mut fp2 = crate::ViewportPresenter::for_surface(&r2, wgpu::TextureFormat::Rgba8UnormSrgb, crate::SdrSurfaceColor::Srgb).unwrap();
    let view2 = layer_render::ViewState {
        document_to_surface: [0.125, 0., 0., 0.125, 0., 0.],
        width_px: view_w[0],
        height_px: view_w[1],
    };

    let make_row = |tapered: bool| -> Vec<layer_render::Dab> {
        let mut out = Vec::new();
        let mut x = 128.0f32;
        while x <= 4992.0 {
            let mut d = dab([1.; 4]);
            d.center = Point { x, y: 512.0 };
            let rad = if tapered && x <= 256.0 { 4.0 } else { 48.0 };
            d.radii = [rad, rad];
            d.flow = 1.;
            d.hardness = 1.;
            out.push(d);
            x += 32.0;
        }
        out
    };
    let mut broad = request(1770, base_sel.clone(), SelectionPaintMode::Gray, 1.);
    broad.gray = 1.0;
    broad.dabs = make_row(false);
    assert!(self::paint(&mut r2, &broad).unwrap());
    pollster::block_on(p2.prepare(&r2)).unwrap();
    p2.present(&r2, &t2.create_view(&Default::default()), view2, [1.; 4]).unwrap();

    let mut replay = request(1770, base_sel, SelectionPaintMode::Gray, 1.);
    replay.gray = 1.0;
    replay.dabs = make_row(true);
    replay.restart = true;
    replay.finish = true;
    let first_done = self::paint(&mut r2, &replay).unwrap();
    assert!(!first_done, "40-page tapered restart must yield after first finish piece");
    pollster::block_on(p2.prepare(&r2)).unwrap();
    p2.present(&r2, &t2.create_view(&Default::default()), view2, [1.; 4]).unwrap();
    pollster::block_on(fp2.prepare(&r2)).unwrap();
    fp2.present(&r2, &ft2.create_view(&Default::default()), view2, [1.; 4]).unwrap();
    assert!(
        page_bytes(&r2, &t2) == page_bytes(&r2, &ft2),
        "same-ID restart pending finish must repaint replaced cap so kept present matches fresh"
    );
}

#[test]
fn inverted_paged_selection_readback_counts_replaced_pages_once() {
    let extent = [1024u32, 1024u32];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let doc = paint_document(extent, "inverted-readback-budget");
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    let budget = r.factory.memory_budget().clone();

    let mut fill1 = request(1780, Selection::empty(), SelectionPaintMode::Gray, 0.75);
    fill1.gray = 1.0;
    fill1.dabs.clear();
    fill1.enclosed = Some(Arc::new(Selection::full()));
    fill1.finish = true;
    while !self::paint(&mut r, &fill1).unwrap() {
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let first = crate::test_support::wait_until("first fill capture", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(first.changed);
    assert_eq!(first.pixels.paged_parts().unwrap().1.len(), 16);

    let inverted = Selection { inverted: true, ..Selection::pixels(first.pixels) };
    let page_bytes = layer_core::SELECTION_PAGE_WORDS as u64 * 4;
    let headroom = 24 * page_bytes;
    let other = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, None);
    let squeeze = budget.import_headroom_bytes().saturating_sub(headroom);
    other.report(layer_core::MemoryReport { ram_bytes: squeeze, pinned_ram_bytes: squeeze, ..Default::default() });

    let mut fill2 = request(1781, inverted.clone(), SelectionPaintMode::Gray, 0.75);
    fill2.gray = 1.0;
    fill2.dabs.clear();
    fill2.enclosed = Some(Arc::new(Selection::full()));
    fill2.finish = true;
    while !self::paint(&mut r, &fill2).unwrap() {
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let second = crate::test_support::wait_until("second fill capture", || r.take_selection_paint().ok_or(()));
    drop(other);
    let second = second.expect("16 replaced inverted pages must commit within 24-page headroom instead of charging 32 pages");
    assert!(second.changed);
    assert_eq!(value(&Selection::pixels(second.pixels), 512, 512), 207);

    let half_rect = Selection::polygon(vec![
        Point { x: 0., y: 0. },
        Point { x: 512., y: 0. },
        Point { x: 512., y: 1024. },
        Point { x: 0., y: 1024. },
    ])
    .unwrap();
    let other2 = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Pinned, None);
    let squeeze2 = budget.import_headroom_bytes().saturating_sub(headroom);
    other2.report(layer_core::MemoryReport { ram_bytes: squeeze2, pinned_ram_bytes: squeeze2, ..Default::default() });
    let mut fill3 = request(1782, inverted, SelectionPaintMode::Gray, 0.75);
    fill3.gray = 1.0;
    fill3.dabs.clear();
    fill3.enclosed = Some(Arc::new(half_rect));
    fill3.finish = true;
    while !self::paint(&mut r, &fill3).unwrap() {
        let _ = r.device.poll(wgpu::PollType::Poll);
    }
    let third = crate::test_support::wait_until("partial inverted fill capture", || r.take_selection_paint().ok_or(()));
    drop(other2);
    let third = third.expect("8 replaced + 8 complemented pages must fit in 24-page headroom");
    let third_sel = Selection::pixels(third.pixels);
    assert_eq!(value(&third_sel, 256, 512), 207, "changed half must update to 207");
    assert_eq!(value(&third_sel, 768, 512), 64, "unchanged half must complement 191 to 64");
}

#[test]
fn failed_edge_shader_ends_stroke_with_error_and_lets_plain_stroke_work() {
    let extent = [128u32, 128];
    let doc = paint_document(extent, "failed-edge-shader");
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), extent) });
    pollster::block_on(
        r.compilation.prepare_all(r.recipes.selection_paint.pipelines.iter().chain(r.selection_clip.pipelines())),
    )
    .unwrap();
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let mut settle_req = request(1790, Selection::empty(), SelectionPaintMode::Add, 1.);
    settle_req.dabs.clear();
    settle_req.area = Some(Arc::new(layer_render::PaintArea {
        region: [0, 0, extent[0], extent[1]],
        side: 256,
        cells: Arc::from(vec![1.0f32; 64 * 64]),
        settle: Some(layer_render::PaintSettle {
            source,
            marks: Arc::from(vec![1u8; 64 * 64]),
            antialias: true,
        }),
    }));
    settle_req.finish = true;

    let batch = r.compilation.batch();
    assert!(!r.paint_selection(&settle_req).unwrap());
    assert_eq!(
        r.selection_paint_outstanding(),
        Some(frame_demand::Outstanding::Blocked(frame_demand::Input::Compile))
    );
    object_network::edge_pipelines(&r.device)[0].fail("injected edge shader failure");
    assert_eq!(r.selection_paint_outstanding(), Some(frame_demand::Outstanding::Runnable));
    let err = r.paint_selection(&settle_req).unwrap_err();
    assert!(
        matches!(err, GpuRasterError::Effect(ref msg) if msg.contains("injected edge shader failure")),
        "expected Effect error for failed edge shader, got {err:?}"
    );
    assert_eq!(r.selection_paint_outstanding(), None);
    drop(batch);

    let mut plain = request(1791, Selection::empty(), SelectionPaintMode::Add, 1.);
    plain.finish = true;
    assert!(self::paint(&mut r, &plain).unwrap());
    let reply = crate::test_support::wait_until("plain stroke after edge failure timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(reply.changed);
    assert_eq!(value(&Selection::pixels(reply.pixels), 64, 64), 255);
}

#[test]
fn capture_budget_exceeded_in_area_settle_refuses_as_stroke_memory_letting_next_stroke_succeed() {
    use layer_core::authored::*;
    let extent = [1536u32, 1536];
    let mut artwork = Artwork::new(extent).unwrap();
    let image = Image::new(layer_core::color::source::rgba8_source([256; 2], |x, y| {
        if (x as f32 - 128.).hypot(y as f32 - 128.) < 70. { [210, 60, 40, 255] } else { [240, 240, 240, 255] }
    }));
    let stack = artwork.compositions.get(artwork.root).unwrap().result;
    for _ in 0..80 {
        let mut object = ImageObject::new(image.clone());
        object.interpolation = ImageInterpolation::Nearest;
        object.affine = Affine64([f64::from(extent[0]) / 256., 0., 0., f64::from(extent[1]) / 256., 0., 0.]);
        let object = artwork.objects.insert(PortableId::random(), object).unwrap();
        let owner = artwork.occurrences.insert(PortableId::random(), Occurrence::new(OccurrenceContent::Objects(object), "Image")).unwrap();
        artwork.stacks.get_mut(stack).unwrap().entries.push(owner);
    }
    let doc = layer_core::Document::from_artwork(artwork).unwrap();
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, ..packet(doc.scene(), [256, 256]) });
    r.document_extent = extent;
    let source = layer_render::RegionSource::Scene { snapshot: doc.snapshot(), scope: SceneScope::All };
    let (gw, gh) = (64usize, 64usize);
    let mut cells = vec![0.0f32; gw * gh];
    let mut marks = vec![0u8; gw * gh];
    for y in 0..gh {
        for x in 0..gw {
            let d = 20. - (x as f32 - 32.).hypot(y as f32 - 32.);
            cells[y * gw + x] = (d * 0.5).clamp(-6., 6.);
            if (x as f32 - 32.).hypot(y as f32 - 32.) < 5. { marks[y * gw + x] = 1; }
        }
    }
    pollster::block_on(r.compilation.prepare_all(
        r.recipes.selection_paint.pipelines.iter()
            .chain(r.selection_clip.pipelines())
            .chain(object_network::edge_pipelines(&r.device).iter()),
    )).unwrap();

    let mut offset_req = request(1750, Selection::empty(), SelectionPaintMode::Add, 1.);
    offset_req.dabs.clear();
    offset_req.area = Some(Arc::new(layer_render::PaintArea {
        region: [80, 80, 1280, 1280],
        side: 256,
        cells: Arc::from(cells.clone()),
        settle: Some(layer_render::PaintSettle { source: source.clone(), marks: Arc::from(marks.clone()), antialias: true }),
    }));
    offset_req.finish = true;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let err = loop {
        assert!(std::time::Instant::now() < deadline, "offset 80-layer settle timed out");
        match r.paint_selection(&offset_req) {
            Ok(true) => panic!("320 MiB offset capture must refuse above 256 MiB capture budget"),
            Ok(false) => {
                let _ = r.device.poll(wgpu::PollType::Poll);
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            Err(err) => break err,
        }
    };
    assert_eq!(err, GpuRasterError::StrokeMemory, "capture budget refusal in AreaSettle must classify as StrokeMemory");

    let mut aligned_req = request(1751, Selection::empty(), SelectionPaintMode::Add, 1.);
    aligned_req.dabs.clear();
    aligned_req.area = Some(Arc::new(layer_render::PaintArea {
        region: [0, 0, 256, 256],
        side: 256,
        cells: Arc::from(cells),
        settle: Some(layer_render::PaintSettle { source, marks: Arc::from(marks), antialias: true }),
    }));
    aligned_req.finish = true;
    while !r.paint_selection(&aligned_req).unwrap() {
        assert!(std::time::Instant::now() < deadline, "aligned B settle timed out");
        let _ = r.device.poll(wgpu::PollType::Poll);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let reply = crate::test_support::wait_until("aligned B capture timed out", || r.take_selection_paint().ok_or(())).unwrap();
    assert!(reply.changed);
}

#[test]
fn staged_chisel_selection_paint_waits_for_its_unbound_paper_before_binding() {
    use layer_core::{DefaultBrushPreset, Document, DocumentNames, ImageResolution, StrokeTool};
    use layer_render::DabStyle;

    let color = layer_core::color::DocumentColor::default();
    let reference = WgpuRasterizer::new_native_headless(color).unwrap();
    let mut r = crate::test_support::staged_renderer(&reference, color);
    r.papers = crate::paper::Papers::from_recipes(Arc::new(crate::paper::Recipes::new(&r.device)));

    let mut doc = Document::new(
        layer_core::authored::PortableId::random(),
        128,
        128,
        DocumentNames { paint: "Ink".into(), paper: "Paper".into() },
    );
    doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().resolution = Some(ImageResolution::ppi(600));
    doc.fit_papers_to_resolution();
    let brush = layer_core::default_brush(DefaultBrushPreset::Chisel);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    r.prepare_startup(&doc, &brush, false).unwrap();
    crate::test_support::wait_startup(&mut r, deadline, |p| p.brush_ready, format_args!("chisel startup"));
    r.document_extent = [128, 128];

    let mut drawing_style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    drawing_style.paper = doc.nearest_paper_binding(doc.drawing_target());
    let selection_style = DabStyle::for_brush(&brush, StrokeTool::Brush);
    let drawing_id = crate::paper::PaperTile::id_for(&WgpuRasterizer::grain_paper_binding(&drawing_style).unwrap()).unwrap();
    let selection_id = crate::paper::PaperTile::id_for(&WgpuRasterizer::grain_paper_binding(&selection_style).unwrap()).unwrap();
    assert_ne!(drawing_id, selection_id);
    assert!(r.papers.view(&drawing_id).is_some());
    assert!(r.papers.view(&selection_id).is_none());

    let mut contact = dab([1.; 4]);
    contact.center = Point { x: 64., y: 64. };
    contact.radii = [16.; 2];
    contact.flow = 1.;
    contact.hardness = 1.;
    let update = SelectionPaint {
        id: 1801,
        before: Arc::new(Selection::empty()),
        mode: SelectionPaintMode::Gray,
        opacity: 1.,
        gray: 1.,
        gradient: None,
        style: selection_style,
        dabs: vec![contact],
        enclosed: None,
        area: None,
        finish: false,
        restart: false,
    };

    assert!(!self::paint(&mut r, &update).unwrap());
    assert!(r.selection_paint_damage.is_empty());
    assert!(r.selection_painter.as_ref().unwrap().active.is_none());
    assert_eq!(r.selection_painter.as_ref().unwrap().paper.as_ref(), Some(&selection_id));
    assert!(r.selection_paint_outstanding().is_some());

    while r.papers.view(&selection_id).is_none() {
        r.poll_startup().unwrap();
        assert!(std::time::Instant::now() < deadline, "selection paper tile did not bake");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(r.selection_paint_outstanding(), Some(frame_demand::Outstanding::Runnable));
    assert!(self::paint(&mut r, &update).unwrap());
    assert!(r.selection_painter.as_ref().unwrap().paper.is_none());

    let mask = receive(&mut r, update);
    assert!(value(&mask, 64, 64) > 0, "expected coverage under Chisel dab");
    assert_eq!(value(&mask, 2, 2), 0, "expected zero coverage outside Chisel dab");
    assert_eq!(value(&mask, 125, 125), 0, "expected zero coverage at far corner");

    drop(r);
    drop(reference);
    crate::startup::finish_shader_compiler_shutdown();
}
