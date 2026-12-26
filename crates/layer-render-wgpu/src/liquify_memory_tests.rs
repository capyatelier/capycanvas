use super::*;
use layer_engine::{CanvasEngine, InputProducer, PenEvent, PenPhase, SampleFlags, ViewTransform, input_queue};

const EXTENT: [u32; 2] = [3072, 2048];
const FIT: f32 = 0.25;
const FRAME_NS: u64 = 16_666_667;
const SAMPLE_FRAMES: usize = 240;
const SETTLE_FRAMES: usize = 600;

type Contents = BTreeMap<layer_core::raster::TileKey, Vec<u8>>;

struct Canvas {
    engine: CanvasEngine<WgpuRasterizer>,
    input: InputProducer<PenEvent>,
    target: SourceTarget,
    presenter: ViewportPresenter,
    shown: wgpu::Texture,
    clock: u64,
    sequence: u64,
    refused: Vec<u64>,
    peak: u64,
}

struct Memory { admitted: u64, strokes: u64 }

fn promised(budget: &layer_core::MemoryBudget) -> u64 {
    budget.flush_reports();
    let ledger = budget.snapshot();
    ledger.ram_pinned_bytes - ledger.rows.iter().flatten().map(|row| row.pinned_ram_bytes).sum::<u64>()
        - ledger.devices.iter().filter(|device| device.unified).map(|device| device.pinned_bytes).sum::<u64>()
}

impl Canvas {
    fn photo(budget_mib: u64) -> Self { Self::photo_of(EXTENT, layer_core::color::SampleDepth::U8, budget_mib) }
    fn photo_of(extent: [u32; 2], depth: layer_core::color::SampleDepth, budget_mib: u64) -> Self {
        let photo = layer_core::color::source::rgba8_source(extent, |x, y| [
            ((3 * x + y / 8) % 251) as u8, ((5 * y + x / 8) % 241) as u8, (((x + y) / 4 + x * y % 31) % 197) as u8, 255]);
        Self::open(Arc::unwrap_or_clone(photo), depth, layer_core::DeviceMemoryFacts { budget_bytes: Some(budget_mib << 20), ..Default::default() })
    }
    fn rgb_photo(facts: layer_core::DeviceMemoryFacts) -> Self {
        use layer_core::color::source::{SourceBuilder, SourceChannels, SourceInterpretation};
        let interpretation = SourceInterpretation { channels: SourceChannels::Rgb, depth: layer_core::color::SampleDepth::U8, profile: Default::default(), profile_assumed: false };
        let mut photo = SourceBuilder::new(EXTENT, interpretation, layer_core::ProjectLimits::default().asset_bytes as usize).unwrap();
        for y in 0..EXTENT[1] {
            photo.push_row(&(0..EXTENT[0]).flat_map(|x| [((3 * x + y / 8) % 251) as u8, ((5 * y + x / 8) % 241) as u8, ((x + y) / 4 % 197) as u8]).collect::<Vec<_>>()).unwrap();
        }
        Self::open(photo.finish().unwrap(), layer_core::color::SampleDepth::U8, facts)
    }
    fn open(photo: layer_core::color::source::SourceImage, depth: layer_core::color::SampleDepth, facts: layer_core::DeviceMemoryFacts) -> Self {
        let extent = photo.extent;
        let document = layer_color::photo_project(photo, Default::default(), "Photo".into(), depth).unwrap();
        let target = document.active_target().unwrap();
        let r = crate::memory::memory_tests::renderer(document.composition().color, facts).unwrap();
        let view = layer_render::ViewState { width_px: (extent[0] as f32 * FIT) as u32, height_px: (extent[1] as f32 * FIT) as u32,
            document_to_surface: [FIT, 0., 0., FIT, 0., 0.] };
        let (input, consumer) = input_queue(1024);
        let engine = CanvasEngine::new(r, document, consumer, view, ViewTransform { revision: 1, surface_to_document: [1. / FIT, 0., 0., 1. / FIT, 0., 0.] }).unwrap();
        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let shown = engine.backend().device().create_texture(&wgpu::TextureDescriptor {
            label: Some("liquify memory presentation"), size: wgpu::Extent3d { width: view.width_px, height: view.height_px, depth_or_array_layers: 1 },
            mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[],
        });
        let presenter = ViewportPresenter::for_surface(engine.backend(), format, SdrSurfaceColor::Srgb).unwrap();
        let mut canvas = Self { engine, input, target, presenter, shown, clock: 1_000_000_000, sequence: 0, refused: Vec::new(), peak: 0 };
        assert!(canvas.settle(), "the photo must open");
        canvas
    }
    fn brush(&mut self, preset: layer_core::DefaultBrushPreset, diameter: f32) {
        self.engine.set_brush(layer_core::BrushSnapshot { diameter, ..layer_core::default_brush(preset) }).unwrap();
    }
    fn frame(&mut self, at: u64) {
        self.clock = at.max(self.clock + 1);
        self.engine.render_frame_at(self.clock).unwrap();
        self.presenter.present(self.engine.backend(), &self.shown.create_view(&Default::default()), self.engine.view(), [0.12, 0.12, 0.12, 1.]).unwrap();
        self.engine.backend_mut().wait_idle().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
        self.peak = self.peak.max(self.original_bytes());
    }
    fn idle(&self) -> bool {
        let (engine, r) = (&self.engine, self.engine.backend());
        !engine.has_pending_input() && !engine.has_pending_document_edits() && !engine.raster_backing_pending() && !engine.has_active_stroke()
            && r.settled() && engine.document().scene().raster(self.target).unwrap().host_backed() && r.has_presentable_frame() && !crate::scene::scale::tests::publication_pending(r)
    }
    fn settle(&mut self) -> bool {
        for _ in 0..SETTLE_FRAMES {
            self.frame(self.clock + FRAME_NS);
            if self.idle() { return true; }
        }
        false
    }
    fn ovals(&mut self, center: [f32; 2], radius: f32, contacts: u64) -> bool {
        const STEPS: u64 = 32;
        let view = self.engine.view();
        let start_ns = self.clock.max(60_000_000_000);
        let mut held = false;
        for contact in 0..contacts {
            for step in 0..=STEPS {
                let angle = step as f32 * std::f32::consts::TAU / STEPS as f32;
                let phase = if step == 0 { PenPhase::Down } else if step == STEPS { PenPhase::Up } else { PenPhase::Move };
                self.sequence += 1;
                let timestamp_ns = start_ns + contact * 4_001_000_000 + step * 4_000_000_000 / STEPS;
                self.input.push(PenEvent { timestamp_ns, view_revision: 1, pressure: if phase == PenPhase::Up { 0. } else { 1. },
                    ..crate::test_support::pen(self.sequence, phase, [view.width_px as f32 * (center[0] + radius * angle.cos()), view.height_px as f32 * (center[1] + radius * angle.sin())], SampleFlags::PRIMARY) }).unwrap();
                let refusals = self.engine.metrics().stroke_memory_refusals;
                self.frame(timestamp_ns);
                for _ in 1..if held || step == STEPS { 1 } else { SAMPLE_FRAMES } {
                    if !self.engine.has_pending_input() && !self.engine.has_pending_document_edits() { break; }
                    self.frame(self.clock + FRAME_NS);
                }
                if self.engine.metrics().stroke_memory_refusals != refusals { self.refused.push(step); }
                held |= self.engine.has_pending_input() && step != STEPS;
            }
        }
        self.settle()
    }
    fn memory(&self) -> Memory {
        let r = self.engine.backend();
        let mut strokes = 0;
        for stroke in r.liquify.iter().flat_map(|liquify| liquify.strokes.values()) {
            layer_core::liquify::Field::resources(&stroke.field, &mut |_, bytes| strokes += bytes as u64);
        }
        Memory { admitted: r.raster_tiers.admitted.used(), strokes }
    }
    fn original_bytes(&self) -> u64 {
        let mut atlases = BTreeMap::new();
        let mut visit = |id: u64, bytes: usize| if bytes as u64 == ORIGINAL_ATLAS_BYTES { atlases.insert(id, ORIGINAL_ATLAS_BYTES); };
        for stroke in self.engine.backend().liquify.iter().flat_map(|liquify| liquify.strokes.values()) {
            layer_core::liquify::Field::resources(&stroke.field, &mut visit);
        }
        let SourceTarget::Paint(paint) = self.target else { unreachable!() };
        if let Some(state) = self.engine.document().scene().paint(paint).and_then(|source| source.raster.liquify()) {
            layer_core::liquify::Field::resources(&*state.field, &mut visit);
        }
        atlases.values().sum()
    }
    fn prepared(&self, coordinate: [u32; 2]) -> Option<crate::scene::sources::PreparedSourcePixels> {
        let SourceTarget::Paint(paint) = self.target else { unreachable!() };
        let (base, r) = (self.engine.document().artwork.paint.get(paint)?.base.clone()?, self.engine.backend());
        r.liquify_sources.as_ref()?.image(base.image.storage(), coordinate, r.document_color().space)
    }
    fn photo_page_bytes(&self) -> u64 {
        let data = self.engine.document().scene().raster(self.target).unwrap().wait_data().unwrap();
        self.engine.backend().paint_layers.iter().filter(|layer| layer.id == self.target).flat_map(|layer| &layer.pages)
            .filter(|page| !data.tiles.contains_key(&layer_core::raster::TileKey { plane: layer_core::raster::RasterPlane::Color, coordinate: page.coordinate }))
            .map(|page| page.primary.storage_bytes() + page.secondary.as_ref().map_or(0, |surface| surface.storage_bytes())).sum()
    }
    fn take(&mut self, bytes: u64) -> Option<crate::residency::Reservation> {
        for _ in 0..SETTLE_FRAMES {
            if let Ok(taken) = self.engine.backend_mut().admit_raster_working(bytes,crate::frame_demand::Allowance::Fresh) { return Some(taken); }
            if self.engine.backend().next_frame() == layer_render::FrameDemand::Work { self.frame(self.clock + FRAME_NS); continue; }
            self.engine.backend_mut().wait_idle().unwrap();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        None
    }
    fn revisions(&mut self, original: &layer_core::Artwork) -> Vec<Contents> {
        let mut revisions = vec![self.contents()];
        while self.engine.undo().unwrap() {
            assert!(self.settle());
            revisions.push(self.contents());
        }
        assert!(self.engine.document().artwork == *original, "Undo returns the photo");
        for committed in revisions.iter().rev().skip(1) {
            assert!(self.engine.redo().unwrap() && self.settle());
            assert!(self.contents() == *committed, "Redo returns each committed contact");
        }
        revisions.reverse();
        revisions
    }
    fn pixels(&self) -> Vec<u8> { crate::layer_tests::page_bytes(self.engine.backend(), &self.shown) }
    fn contents(&self) -> Contents {
        self.engine.document().scene().raster(self.target).unwrap().wait_data().unwrap().tiles.iter()
            .map(|(key, tile)| (*key, tile.wait_backing().unwrap().decode_on_worker().unwrap())).collect()
    }
}

#[test]
fn a_stroke_refused_its_own_memory_after_it_drew_commits_what_it_drew_once_and_the_next_stroke_commits() {
    for preset in [layer_core::DefaultBrushPreset::LiquifyPush, layer_core::DefaultBrushPreset::DitherBlender] {
        let mut canvas = Canvas::photo(384);
        canvas.brush(preset, 740.);
        let (document, before, shown, refusals) = (canvas.engine.document().clone(), canvas.memory(), canvas.pixels(), canvas.engine.metrics().stroke_memory_refusals);
        assert!(canvas.ovals([0.5; 2], 1. / 3., 1), "{preset:?}: the stroke must end within {SETTLE_FRAMES} frames of its last input, not wait on {:?}", canvas.engine.backend().outstanding_terms());
        assert_eq!(canvas.engine.metrics().stroke_memory_refusals, refusals + 1, "{preset:?}: the painter is told once that the stroke found no memory");
        assert!(matches!(canvas.refused[..], [step] if step > 0), "{preset:?}: memory refuses the stroke after it drew: {:?}", canvas.refused);
        let after = canvas.memory();
        assert_eq!([after.admitted, after.strokes], [before.admitted, before.strokes], "{preset:?}: the refused stroke returns its Liquify maps and originals");
        let (drawn, kept) = (canvas.contents(), canvas.pixels());
        assert!(canvas.engine.document().revision == document.revision + 1 && canvas.engine.document().artwork != document.artwork, "{preset:?}: what the refused stroke drew commits as one revision");
        assert!(kept != shown, "{preset:?}: the canvas keeps what the refused stroke drew");
        canvas.brush(preset, 200.);
        assert!(canvas.ovals([0.5; 2], 1. / 8., 1), "{preset:?}: a stroke that fits must end");
        assert_eq!((canvas.engine.document().revision, canvas.engine.metrics().stroke_memory_refusals), (document.revision + 2, refusals + 1), "{preset:?}: the next stroke commits one revision");
        let (painted, pushed) = (canvas.contents(), canvas.pixels());
        assert!(painted != drawn && pushed != kept, "{preset:?}: the committed stroke changes the drawing");
        assert!(canvas.engine.undo().unwrap() && canvas.settle());
        assert!(canvas.contents() == drawn && canvas.pixels() == kept, "{preset:?}: Undo returns what the refused stroke drew");
        assert!(canvas.engine.undo().unwrap() && canvas.settle());
        assert!(canvas.engine.document().artwork == document.artwork && canvas.pixels() == shown, "{preset:?}: a second Undo returns the photo");
        assert!(!canvas.engine.undo().unwrap(), "{preset:?}: the refused stroke is one history entry");
        assert!(canvas.engine.redo().unwrap() && canvas.engine.redo().unwrap() && canvas.settle());
        assert!(canvas.contents() == painted && canvas.pixels() == pushed, "{preset:?}: Redo returns both strokes");
    }
}

#[test]
fn a_drawn_stroke_closes_and_finalizes_once_with_all_other_room_pinned() {
    const STEPS: u64 = 16;
    for preset in [layer_core::DefaultBrushPreset::LoadedOil, layer_core::DefaultBrushPreset::LiquifyPush] {
        let mut canvas = Canvas::photo(1024);
        canvas.brush(preset, 200.);
        let (document, refusals) = (canvas.engine.document().clone(), canvas.engine.metrics().stroke_memory_refusals);
        let (view, start) = (canvas.engine.view(), canvas.clock.max(60_000_000_000));
        let mut pinned = Vec::new();
        for step in 0..=STEPS {
            let angle = step as f32 * std::f32::consts::TAU / (2 * STEPS) as f32;
            let phase = if step == 0 { PenPhase::Down } else if step == STEPS { PenPhase::Up } else { PenPhase::Move };
            if phase == PenPhase::Up {
                assert!(canvas.engine.has_active_stroke() && canvas.engine.metrics().stroke_memory_refusals == refusals, "{preset:?}: the stroke draws before its room is pinned");
                pinned = crate::memory::memory_tests::pin_every_free_byte(canvas.engine.backend_mut());
            }
            canvas.sequence += 1;
            let timestamp_ns = start + step * 125_000_000;
            canvas.input.push(PenEvent { timestamp_ns, view_revision: 1, pressure: if phase == PenPhase::Up { 0. } else { 1. },
                ..crate::test_support::pen(canvas.sequence, phase, [view.width_px as f32 * (0.5 + angle.cos() / 8.), view.height_px as f32 * (0.5 + angle.sin() / 8.)], SampleFlags::PRIMARY) }).unwrap();
            canvas.frame(timestamp_ns);
            for _ in 1..SAMPLE_FRAMES {
                if !canvas.engine.has_pending_input() && !canvas.engine.has_pending_document_edits() { break; }
                canvas.frame(canvas.clock + FRAME_NS);
            }
        }
        assert!(canvas.settle(), "{preset:?}: the close and its finalization finish with all other room pinned, not wait on {:?}", canvas.engine.backend().outstanding_terms());
        let told = canvas.engine.metrics().stroke_memory_refusals - refusals;
        for _ in 0..8 { canvas.frame(canvas.clock + FRAME_NS); }
        assert!(told == 0 && canvas.engine.metrics().stroke_memory_refusals == refusals, "{preset:?}: neither the pen-up frame nor its close is refused, so the painter is not told: {told} then {}", canvas.engine.metrics().stroke_memory_refusals - refusals);
        assert!(canvas.engine.document().revision == document.revision + 1 && canvas.engine.document().artwork != document.artwork, "{preset:?}: the stroke commits as one revision");
        drop(pinned);
        assert!(canvas.engine.undo().unwrap() && canvas.settle() && canvas.engine.document().artwork == document.artwork, "{preset:?}: one Undo returns the photo");
        assert!(!canvas.engine.undo().unwrap(), "{preset:?}: the stroke is one history entry");
    }
}

#[test]
fn a_lift_refuses_new_outputs_beyond_the_device_room_and_closes_the_drawn_prefix() {
    let mut canvas = Canvas::photo(1024);
    canvas.brush(layer_core::DefaultBrushPreset::GPen, 180.);
    let (original, original_pixels, told) = (canvas.engine.document().clone(), canvas.pixels(), canvas.engine.metrics().stroke_memory_refusals);
    let view = canvas.engine.view();
    let pen = |canvas: &mut Canvas, phase: PenPhase, x: f32| {
        canvas.sequence += 1;
        let timestamp_ns = canvas.clock.max(60_000_000_000) + 125_000_000;
        canvas.input.push(PenEvent { timestamp_ns, view_revision: 1,
            ..crate::test_support::pen(canvas.sequence, phase, [view.width_px as f32 * x, view.height_px as f32 * 0.5], SampleFlags::PRIMARY) }).unwrap();
        canvas.frame(timestamp_ns);
    };
    for (phase, x) in [(PenPhase::Down, 0.12), (PenPhase::Move, 0.15), (PenPhase::Move, 0.18), (PenPhase::Move, 0.21)] {
        pen(&mut canvas, phase, x);
        for _ in 0..SAMPLE_FRAMES {
            if !canvas.engine.has_pending_input() && !canvas.engine.has_pending_document_edits() {break;}
            canvas.frame(canvas.clock + FRAME_NS);
        }
    }
    let r = canvas.engine.backend();
    let stroke = r.drawn.prefix().expect("a prefix has been submitted").0;
    assert!(r.drawn.refusal(stroke).drawn > 0 && canvas.engine.has_active_stroke());
    let prefix_pixels = canvas.pixels();
    assert!(prefix_pixels != original_pixels, "the submitted prefix changes the picture");
    let held = crate::memory::memory_tests::pin_every_free_byte(canvas.engine.backend_mut());
    assert!(!held.is_empty(), "the test pins the remaining device room");
    let budget = canvas.engine.backend().factory.memory_budget().clone();
    let pins = || { budget.flush_reports(); budget.snapshot().devices[0].pinned_bytes };
    let before = pins();
    let paint_before = canvas.engine.backend().pinned_paint_bytes();
    let mut greatest_paint = paint_before;
    let lift_at = canvas.clock + 250_000_000;
    for (phase, at) in [(PenPhase::Move, lift_at - 125_000_000), (PenPhase::Up, lift_at)] {
        canvas.sequence += 1;
        canvas.input.push(PenEvent { timestamp_ns: at, view_revision: 1,
            ..crate::test_support::pen(canvas.sequence, phase, [view.width_px as f32 * 0.92, view.height_px as f32 * 0.5], SampleFlags::PRIMARY) }).unwrap();
    }
    canvas.frame(lift_at);
    for _ in 0..SETTLE_FRAMES {
        greatest_paint = greatest_paint.max(canvas.engine.backend().pinned_paint_bytes());
        if canvas.idle() {break;}
        canvas.frame(canvas.clock + FRAME_NS);
    }
    assert_eq!(canvas.engine.metrics().stroke_memory_refusals, told + 1, "the unsubmitted pen-up dabs cannot borrow a closing stroke's emergency room");
    assert!(greatest_paint <= paint_before, "a refused new group cannot increase pinned paint bytes: {greatest_paint} > {paint_before}");
    assert!(canvas.idle(), "the already-drawn prefix closes with the rest of the device pinned: {:?}", canvas.engine.backend().outstanding_terms());
    assert!(pins() <= before, "the closed prefix releases its capture room without increasing pinned device bytes");
    drop(held);
    assert!(canvas.settle());
    assert_eq!(canvas.engine.document().revision, original.revision + 1, "the submitted prefix is one history entry");
    let kept = canvas.pixels();
    let pixel = |image: &[u8], x: f32| {
        let index = 4 * ((view.height_px / 2) * view.width_px + (view.width_px as f32 * x) as u32) as usize;
        <[u8; 4]>::try_from(&image[index..index+4]).unwrap()
    };
    assert_ne!(pixel(&prefix_pixels, 0.15), pixel(&original_pixels, 0.15), "the prefix painted the starting region");
    assert_eq!(pixel(&kept, 0.15), pixel(&prefix_pixels, 0.15), "the submitted paint survives the close");
    assert_eq!(pixel(&kept, 0.8), pixel(&original_pixels, 0.8), "the unsubmitted suffix leaves the distant photo unchanged");
    let committed = canvas.contents();
    assert!(!committed.is_empty());
    assert!(canvas.engine.undo().unwrap() && canvas.settle());
    assert!(canvas.engine.document().artwork == original.artwork && canvas.pixels() == original_pixels);
    assert!(!canvas.engine.undo().unwrap(), "one Undo removes the entire committed prefix");
    assert!(canvas.engine.redo().unwrap() && canvas.settle());
    assert!(canvas.contents() == committed && canvas.pixels() == kept);
    assert!(canvas.ovals([0.8, 0.5], 1. / 16., 1), "the next stroke can paint");
    assert_eq!(canvas.engine.metrics().stroke_memory_refusals, told + 1, "the refusal is reported once");
    assert!(canvas.contents() != committed && canvas.pixels() != kept);
    assert!(canvas.engine.undo().unwrap() && canvas.settle());
    assert!(canvas.contents() == committed && canvas.pixels() == kept);
}

#[test]
fn a_stroke_frame_held_on_its_lane_reclaim_asks_for_its_turn_once_the_reclaim_settles() {
    let mut canvas = Canvas::photo(1024);
    canvas.brush(layer_core::DefaultBrushPreset::GPen, 60.);
    canvas.engine.backend_mut().set_preparation_wake(Arc::new(|| {}));
    let (start, told) = (canvas.engine.document().revision, canvas.engine.metrics().stroke_memory_refusals);
    let view = canvas.engine.view();
    let pen =|canvas: &mut Canvas, phase: PenPhase, x: f32| {
        canvas.sequence += 1;
        let timestamp_ns = canvas.clock.max(60_000_000_000) + FRAME_NS;
        canvas.input.push(PenEvent { timestamp_ns, view_revision: 1, pressure: if phase == PenPhase::Up { 0. } else { 1. },
            ..crate::test_support::pen(canvas.sequence, phase, [view.width_px as f32 * x, view.height_px as f32 * 0.5], SampleFlags::PRIMARY) }).unwrap();
        canvas.frame(timestamp_ns);
        for _ in 0..SAMPLE_FRAMES { if !canvas.engine.has_pending_input() { break; } canvas.frame(canvas.clock + FRAME_NS); }
    };
    for (phase, x) in [(PenPhase::Down, 0.2), (PenPhase::Move, 0.25), (PenPhase::Move, 0.3)] { pen(&mut canvas, phase, x); }
    let stroke = canvas.engine.backend().drawn.prefix().map(|(stroke, _)| stroke).expect("the stroke draws before its room is pinned");
    let pinned = crate::memory::memory_tests::pin_every_free_byte(canvas.engine.backend_mut());
    let victim = canvas.engine.backend().scene_tiers.display.heap().lease(&Arc::default());
    victim.offer(1 << 30, 0);
    let r = canvas.engine.backend_mut();
    let claimant = r.memory.claim(Some(stroke));
    assert!(r.admit_raster_working(1 << 20, crate::frame_demand::Allowance::Fresh).is_err() && r.lane_waits(), "the stroke's reclaim waits on its victim");
    r.memory.claim(claimant);
    pen(&mut canvas, PenPhase::Move, 0.8);
    for _ in 0..SETTLE_FRAMES { if canvas.engine.frame_demand() != layer_render::FrameDemand::Work { break; } canvas.frame(canvas.clock + FRAME_NS); }
    assert!(canvas.engine.has_active_stroke() && canvas.engine.backend().lane_waits() && canvas.engine.frame_demand() != layer_render::FrameDemand::Work,
        "the held frame sleeps while its reclaim waits: {:?}", canvas.engine.backend().outstanding_terms());
    drop(victim);
    assert_eq!(canvas.engine.frame_demand(), layer_render::FrameDemand::Work, "the settled reclaim asks for the held frame's turn: {:?}", canvas.engine.backend().outstanding_terms());
    canvas.frame(canvas.clock + FRAME_NS);
    drop(pinned);
    if canvas.engine.has_active_stroke() { pen(&mut canvas, PenPhase::Up, 0.85); }
    assert!(canvas.settle(), "the stroke ends, not wait on {:?}", canvas.engine.backend().outstanding_terms());
    let told = canvas.engine.metrics().stroke_memory_refusals - told;
    assert!(canvas.engine.document().revision == start + 1 && told <= 1, "what the stroke drew commits once and the painter is told at most once: {told} notices");
}

#[test]
fn back_to_back_contacts_commit_the_revisions_a_roomy_run_commits() {
    let revisions = |budget: u64| {
        let mut canvas = Canvas::photo(budget);
        canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 740.);
        let original = canvas.engine.document().artwork.clone();
        assert!(canvas.ovals([0.5; 2], 1. / 3., 2), "{budget} MiB: both contacts must end within {SETTLE_FRAMES} frames of the last input, not wait on {:?}", canvas.engine.backend().outstanding_terms());
        (canvas.revisions(&original), canvas.refused)
    };
    let (roomy, refused) = revisions(1024);
    assert_eq!((roomy.len(), refused), (3, Vec::new()), "a roomy run commits both contacts");
    for budget in [512, 560] {
        let (tight, refused) = revisions(budget);
        assert!(tight.len() == 3 && tight[..2] == roomy[..2] && tight[2] != roomy[2], "{budget} MiB: the first contact's pixels are the roomy run's, and the second commits only what it drew");
        assert!(matches!(refused[..], [step] if step > 1), "{budget} MiB: the second contact paints past its first move before memory refuses it: {refused:?}");
    }
}

#[test]
fn a_rebuilt_original_leaves_the_photo_page_it_decoded_to_the_next_admission() {
    const RADIUS: f32 = 1. / 16.;
    let mut canvas = Canvas::photo(1024);
    let SourceTarget::Paint(paint) = canvas.target else { unreachable!() };
    let base = canvas.engine.document().artwork.paint.get(paint).unwrap().base.clone().expect("the photo is the layer's base");
    canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 200.);
    assert!(canvas.ovals([0.5; 2], RADIUS, 1), "the first contact must end");
    let (held, r) = (canvas.original_bytes(), canvas.engine.backend());
    let unpinned = r.raster_tiers.raster.limit() - r.raster_tiers.raster.used() + r.paint_memory_bytes() - r.pinned_paint_bytes();
    let taken = canvas.take(unpinned - (1 << 20)).expect("the lane admits the bytes no edit pins");
    canvas.engine.backend_mut().commit_raster_working(taken);
    assert!(canvas.settle() && canvas.original_bytes() < held, "another edit takes the finished contact's originals");
    let painted: Vec<[u32; 2]> = canvas.contents().keys().map(|key| key.coordinate).collect();
    let (view, start, refusals) = (canvas.engine.view(), canvas.clock + 1_000_000_000, canvas.engine.metrics().stroke_memory_refusals);
    let mut rebuilt = 0;
    for step in 0..=2u64 {
        let angle = step as f32 * std::f32::consts::TAU / 32.;
        let phase = [PenPhase::Down, PenPhase::Move, PenPhase::Up][step as usize];
        canvas.sequence += 1;
        canvas.input.push(PenEvent { timestamp_ns: start + step * 125_000_000, view_revision: 1, pressure: if phase == PenPhase::Up { 0. } else { 1. },
            ..crate::test_support::pen(canvas.sequence, phase, [view.width_px as f32 * (0.5 + RADIUS * angle.cos()), view.height_px as f32 * (0.5 + RADIUS * angle.sin())], SampleFlags::PRIMARY) }).unwrap();
        for _ in 0..SAMPLE_FRAMES {
            canvas.frame(canvas.clock + FRAME_NS);
            assert!(!canvas.engine.has_active_stroke() || canvas.engine.frame_demand() != layer_render::FrameDemand::Wait || !canvas.engine.backend().outstanding_terms().is_empty(),
                "a stroke that waits names what it waits for: step {step}");
            let document = canvas.engine.document();
            let state = document.scene().paint(paint).and_then(|source| source.raster.liquify()).expect("the session keeps its field");
            let originals = state.field.as_any().downcast_ref::<Field>().unwrap().originals.lock().unwrap();
            let cache = canvas.engine.backend().source_tiles.borrow();
            for at in painted.iter().filter(|at| originals.readable(**at)) {
                rebuilt += 1;
                assert_eq!(cache.base_demand(&base, *at), None, "a photo page decoded to rebuild its original is left to the next admission once written: {at:?}");
            }
            drop((cache, originals));
            if !canvas.engine.has_pending_input() && !canvas.engine.has_pending_document_edits() { break; }
        }
    }
    assert!(canvas.settle() && rebuilt != 0, "the second contact rebuilds originals of pages the first one painted");
    assert_eq!(canvas.engine.metrics().stroke_memory_refusals, refusals, "the second contact fits");
}

#[test]
fn a_liquify_session_holds_only_what_its_contact_reads_and_commits_what_a_roomy_run_commits() {
    const LEFT: [f32; 2] = [7. / 24., 0.5];
    const RIGHT: [f32; 2] = [17. / 24., 0.5];
    let session = |pressed: bool| {
        let mut canvas = Canvas::photo(1024);
        let original = canvas.engine.document().artwork.clone();
        canvas.brush(layer_core::DefaultBrushPreset::LoadedOil, 200.);
        assert!(canvas.ovals(LEFT, 1. / 16., 1), "the painted stroke must end");
        canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 200.);
        let mut peaks = Vec::new();
        for center in [LEFT, RIGHT, LEFT] {
            canvas.peak = 0;
            assert!(canvas.ovals(center, 1. / 16., 1), "each Liquify contact must end");
            peaks.push(canvas.peak);
            if pressed {
                let r = canvas.engine.backend();
                let unpinned = r.raster_tiers.raster.limit() - r.raster_tiers.raster.used() + r.paint_memory_bytes() - r.pinned_paint_bytes();
                let taken = canvas.take(unpinned - (1 << 20)).expect("the lane admits the bytes no edit pins");
                assert!(canvas.photo_page_bytes() <= 1 << 20, "another edit takes the pages the session restored from the photo, short of the 1 MiB it leaves: {}", canvas.photo_page_bytes());
                canvas.engine.backend_mut().commit_raster_working(taken);
                assert!(canvas.settle());
            }
        }
        assert_eq!(canvas.refused, Vec::<u64>::new(), "every contact fits");
        (canvas.revisions(&original), peaks)
    };
    let ((roomy, kept), (pressed, held)) = (session(false), session(true));
    assert!(kept[1] > kept[0], "the right contact reads originals the left one did not: {kept:?}");
    assert!(held.iter().all(|peak| *peak <= kept[0]), "under pressure a contact holds no more originals than the first contact read, not those of the whole session: {held:?} against {kept:?}");
    assert!(roomy.len() == 5 && pressed == roomy, "contacts that rebuild their originals commit the pixels of contacts that kept them, through Undo and Redo");
}

#[test]
fn a_fit_push_on_a_selected_photo_layer_restores_without_waiting_on_a_decode_after_the_decoded_cache_is_evicted() {
    const STEPS: u64 = 12;
    let contact = |room: bool| {
        let mut canvas = Canvas::photo(1024);
        let pressure = (!room).then(|| {
            let r = canvas.engine.backend();
            r.device.source_samples.trim_to(0);
            let budget = r.factory.memory_budget().clone();budget.flush_reports();
            budget.admit_import(budget.import_headroom_bytes().saturating_sub(2 << 20)).expect("the test holds all but 2 MiB of free memory")
        });
        canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 512.);
        assert!(canvas.settle(), "the selected Liquify layer settles, not waiting on {:?}", canvas.engine.backend().outstanding_terms());
        let (view, start, refusals) = (canvas.engine.view(), canvas.clock.max(60_000_000_000), canvas.engine.metrics().stroke_memory_refusals);
        let before = crate::test_support::PassCounts::snapshot();
        for step in 0..=STEPS {
            if step == 0 || step == STEPS / 2 { crate::test_support::evict_sources(canvas.engine.backend_mut()); }
            let phase = if step == 0 { PenPhase::Down } else if step == STEPS { PenPhase::Up } else { PenPhase::Move };
            let along = 0.3 + 0.4 * step as f32 / STEPS as f32;
            canvas.sequence += 1;
            let timestamp_ns = start + step * 125_000_000;
            canvas.input.push(PenEvent { timestamp_ns, view_revision: 1, pressure: if phase == PenPhase::Up { 0. } else { 1. },
                ..crate::test_support::pen(canvas.sequence, phase, [view.width_px as f32 * along, view.height_px as f32 * (0.5 - 0.1 * along)], SampleFlags::PRIMARY) }).unwrap();
            canvas.frame(timestamp_ns);
            for _ in 1..SAMPLE_FRAMES {
                if !canvas.engine.has_pending_input() && !canvas.engine.has_pending_document_edits() { break; }
                canvas.frame(canvas.clock + FRAME_NS);
            }
        }
        assert!(canvas.settle(), "the contact ends, not waiting on {:?}", canvas.engine.backend().outstanding_terms());
        let holds = crate::test_support::PassCounts::snapshot().delta(before).restore_decode_holds;
        assert_eq!(canvas.engine.metrics().stroke_memory_refusals, refusals, "room {room}: the contact is never refused");
        drop(pressure);
        (holds, canvas.contents())
    };
    let (holds, prepared) = contact(true);
    assert_eq!(holds, 0, "a contact on the selected layer restores the photo pages it reaches from prepared sources, without a restore waiting on a decode after each eviction");
    let (waits, today) = contact(false);
    assert!(waits > 0, "with no room for the prepared sources the restore decodes on demand");
    assert!(!prepared.is_empty() && today == prepared, "the prepared and on-demand restores commit the same pixels");
}

#[test]
fn selected_liquify_sources_prepare_nothing_until_reclaimable_memory_is_physically_released() {
    let mut canvas = Canvas::rgb_photo(layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() });
    let budget = canvas.engine.backend().factory.memory_budget().clone();
    let before = promised(&budget);
    let ledger = budget.snapshot();
    let reclaimable = budget.register_owner(layer_core::MemoryOwnerKind::Other, layer_core::MemoryClass::Warm, None);
    reclaimable.report(layer_core::MemoryReport { ram_bytes: ledger.ram_limit_bytes - ledger.ram_physical_bytes - before - (8 << 20), ..Default::default() });
    let settle = |canvas: &mut Canvas| (0..SETTLE_FRAMES).any(|_| {
        canvas.frame(canvas.clock + FRAME_NS);
        let promised = promised(&budget);
        let ledger = budget.snapshot();
        assert!(ledger.ram_physical_bytes + promised <= ledger.ram_limit_bytes, "resident {} and promised {promised} bytes stay within the {}-byte limit", ledger.ram_physical_bytes, ledger.ram_limit_bytes);
        canvas.idle()
    });
    canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 512.);
    assert!(settle(&mut canvas), "the selected Liquify layer settles, not waiting on {:?}", canvas.engine.backend().outstanding_terms());
    assert!(canvas.prepared([0; 2]).is_none() && promised(&budget) == before, "while the free room is only reclaimable the set prepares nothing");
    reclaimable.report(layer_core::MemoryReport::default());
    assert!(settle(&mut canvas), "the set fills, not waiting on {:?}", canvas.engine.backend().outstanding_terms());
    assert!(canvas.prepared([0; 2]).is_some() && promised(&budget) > before, "once the room is physically free the set prepares the layer's pages");
}

#[test]
fn a_prepared_liquify_page_stays_charged_after_liquify_is_deselected_until_its_last_reader_drops_it() {
    let mut canvas = Canvas::rgb_photo(layer_core::DeviceMemoryFacts { budget_bytes: Some(1 << 30), ..Default::default() });
    let budget = canvas.engine.backend().factory.memory_budget().clone();
    let before = promised(&budget);
    canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 512.);
    assert!(canvas.settle(), "the selected Liquify layer settles, not waiting on {:?}", canvas.engine.backend().outstanding_terms());
    let reader = canvas.prepared([0; 2]).expect("the selected layer's pages are prepared");
    let (crate::scene::sources::PreparedSourcePixels::NativeSamples(pixels) | crate::scene::sources::PreparedSourcePixels::PremultipliedWorkingPixels(pixels)) = &reader;
    let bytes = pixels.len() as u64;
    canvas.brush(layer_core::DefaultBrushPreset::LoadedOil, 200.);
    canvas.frame(canvas.clock + FRAME_NS);
    assert!(promised(&budget) >= before + bytes, "a converted page another reader holds stays charged after Liquify is deselected: {} of its {bytes} bytes", promised(&budget) - before);
    drop(reader);
    canvas.frame(canvas.clock + FRAME_NS);
    assert_eq!(promised(&budget), before, "the last reader's drop returns the page's charge");
}

#[test]
fn on_unified_memory_a_dab_that_fits_once_the_liquify_sources_yield_takes_their_room_instead_of_being_refused() {
    let mut canvas = Canvas::rgb_photo(layer_core::DeviceMemoryFacts { unified: true, ..Default::default() });
    let budget = canvas.engine.backend().factory.memory_budget().clone();
    let before = promised(&budget);
    canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 512.);
    assert!(canvas.settle(), "the selected Liquify layer settles, not waiting on {:?}", canvas.engine.backend().outstanding_terms());
    let held = promised(&budget) - before;
    assert!(held >= 16 << 20, "the set holds its converted pages: {held} bytes");
    let (mut pinned, mut chunk) = (Vec::new(), 1u64 << 32);
    while chunk >= 64 << 10 {
        match budget.admit_import(chunk) { Some(taken) if taken.covered() => pinned.push(taken), _ => chunk /= 2 }
    }
    let r = canvas.engine.backend_mut();
    r.live_stroke = Some(StrokeId(1)); r.memory.claim(r.live_stroke);
    r.publish_memory(); budget.flush_reports();
    let room = r.raster_tiers.raster.limit().saturating_sub(r.raster_tiers.raster.used());
    let admitted = r.admit_raster_working(room + held / 2, crate::frame_demand::Allowance::Spent);
    assert!(admitted.is_ok() && r.take_lane_failure(StrokeId(1)).is_none(), "the dab takes the room the set yields instead of being refused: {:?}", admitted.as_ref().err());
    drop((admitted, pinned));
}

fn drag<T>(extent: [u32; 2], scale: f32, start: [f32; 2], mut frame: impl FnMut(&mut WgpuRasterizer, &mut dyn FnMut(&mut WgpuRasterizer)) -> T) -> Vec<T> {
    use crate::layer_tests::{dab, placement, preset_style};
    let mut r = crate::memory::memory_tests::renderer(Default::default(), layer_core::DeviceMemoryFacts { budget_bytes: Some(4 << 30), ..Default::default() }).unwrap();
    let mut doc = placement::paint_document(extent, "Liquify passes");
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, y| [(x % 251) as u8, (y % 239) as u8, ((x + y) % 173) as u8, 255]));
    let target = placement::target(&doc);
    let view = layer_render::ViewState { width_px: (extent[0] as f32 * scale) as u32, height_px: (extent[1] as f32 * scale) as u32, document_to_surface: [scale, 0., 0., scale, 0., 0.] };
    crate::test_support::submit_settled(&mut r, FramePacket { view, ..crate::test_support::packet(doc.scene(), extent) });
    let mut style = preset_style(layer_core::DefaultBrushPreset::LiquifyPush);
    style.liquify = Some(Arc::new(layer_core::liquify::Context::for_source(placement::paint(&doc), false)));
    const STEPS: usize = 6;
    (0..=STEPS).map(|step| {
        let mut real = dab([0.; 4]);
        real.center = layer_core::Point { x: start[0] + 90. * step as f32, y: start[1] + 20. * step as f32 };
        real.radii = [140.; 2];real.motion = [40., 10.];real.material[3] = 1.;
        let mut predicted = real;predicted.center.x += 45.;
        let dabs = [real, predicted];
        let mut persistent = crate::test_support::dab_batch(target, style.clone(), real.bounds());
        persistent.stroke_id = StrokeId(53);persistent.stroke_start = step == 0;persistent.stroke_end = step == STEPS;
        let mut preview = crate::test_support::dab_batch(target, style.clone(), predicted.bounds());
        preview.stroke_id = StrokeId(53);preview.kind = DabBatchKind::Preview;preview.stroke_start = false;preview.stroke_end = false;preview.first_dab = 1;
        let batches = [persistent, preview];
        if step == STEPS { placement::paint_mut(&mut doc).raster = layer_core::raster::RasterRevision::pending(); }
        let measured = frame(&mut r, &mut |r: &mut WgpuRasterizer| {
            crate::test_support::submit_ready(r, FramePacket { view, composite_all: false, dabs: &dabs[..if step == STEPS { 1 } else { 2 }], dab_batches: &batches[..if step == STEPS { 1 } else { 2 }],
                ..crate::test_support::packet(doc.scene(), extent) }).unwrap();
        });
        assert_eq!(r.preview_level > 0, scale < 1. && step < STEPS, "the view sets whether color waits for the stroke's end");
        measured
    }).collect()
}

#[test]
fn a_fit_drag_across_original_chunks_reconstructs_no_tile_that_waits_on_another_in_its_step() {
    let frames = drag([4608, 3072], 0.25, [200., 2750.], |r, submit| crate::test_support::liquify_writes(|| submit(r)).1);
    assert!(frames.iter().any(|writes| writes.iter().any(|(_, _, previous)| writes.iter().any(|(_, written, _)| written == previous))),
        "the drag across page row 11 of a 216-page target reconstructs tiles from two chunks of originals");
    for (frame, writes) in frames.iter().enumerate() {
        for (step, written, _) in writes {
            assert!(writes.iter().filter(|(other, again, _)| other == step && again == written).count() == 1
                && writes.iter().all(|(other, _, previous)| other != step || previous != written),
                "frame {frame}: reconstruct step {step:?} writes a surface that another dispatch of the same step writes or reads");
        }
    }
}

#[test]
fn a_fit_drag_across_page_row_11_of_a_204_page_target_reconstructs_each_destination_in_one_dispatch() {
    const EXTENT: [u32; 2] = [4352, 3072];
    let frames = drag(EXTENT, 0.25, [200., 2750.], |r, submit| {
        let writes = crate::test_support::liquify_writes(|| submit(r)).1;
        let crossed = r.liquify.as_ref().unwrap().strokes.values().flat_map(|stroke| stroke.field.tiles.values()).any(|tile| {
            let rows = page_coordinates(tile.source_bounds(EXTENT, true)).map(|[_, y]| y).collect::<BTreeSet<_>>();
            rows.contains(&10) && rows.contains(&11)
        });
        (writes, crossed)
    });
    assert!(frames.iter().any(|(_, crossed)| *crossed), "the drag's source regions span page rows 10 and 11");
    assert!(frames.iter().any(|(writes, _)| !writes.is_empty()), "the drag reconstructs color");
    for (frame, (writes, _)) in frames.iter().enumerate() {
        for (at, (_, written, previous)) in writes.iter().enumerate() {
            assert!(writes.iter().enumerate().all(|(other, (_, again, _))| other == at || again != written)
                && writes.iter().all(|(_, earlier, _)| earlier != previous),
                "frame {frame}: a destination reconstructs in more than one dispatch or from a partial sum");
        }
    }
}

#[test]
fn a_fit_pen_up_across_original_chunks_shares_its_compute_passes_and_reconstructs_what_one_dispatch_per_tile_does() {
    let pen_up = |extent: [u32; 2]| drag(extent, 0.25, [200., 2750.], |r, submit| {
        let before = crate::test_support::PassCounts::snapshot();
        let writes = crate::test_support::liquify_writes(|| submit(r)).1;
        let counts = crate::test_support::PassCounts::snapshot().delta(before);
        let r = &*r;
        let destinations = writes.iter().map(|(_, written, _)| written).filter(|written| writes.iter().all(|(_, _, previous)| previous != *written)).collect::<Vec<_>>();
        let pages = (r.preview_level == 0).then(|| r.paint_layers.iter().flat_map(|layer| layer.pages.iter().map(move |page| (layer.id, page)))
            .filter_map(|(id, page)| {
                let read = r.read_color_page(id, page, false, None).ok()?;
                let reconstructed = destinations.contains(&&read.value().view);
                (reconstructed || page.coordinate[0] < 5 && (9..12).contains(&page.coordinate[1]))
                    .then(|| (page.coordinate, (reconstructed, crate::test_support::float_pixels(r, &read.value().texture))))
            }).collect::<BTreeMap<_, _>>());
        let destinations = destinations.len();
        (counts, writes, destinations, pages)
    }).pop().unwrap();
    let (counts, writes, destinations, blocked) = pen_up([4608, 3072]);
    let (_, _, whole_destinations, whole) = pen_up([4352, 3072]);
    let (blocked, whole) = (blocked.expect("the last frame lifts the pen"), whole.expect("the last frame lifts the pen"));
    assert!(writes.iter().any(|(_, _, previous)| writes.iter().any(|(_, written, _)| written == previous)),
        "the pen-up on the 216-page target sums tiles across two chunks of originals");
    let reconstructed = |pages: &BTreeMap<[u32; 2], (bool, Vec<[f32; 4]>)>| pages.iter().filter(|(_, (written, _))| *written).map(|(at, _)| *at).collect::<BTreeSet<_>>();
    let (tiles, whole_tiles) = (reconstructed(&blocked), reconstructed(&whole));
    assert!(tiles.len() == destinations && whole_tiles.len() == whole_destinations && tiles == whole_tiles && tiles.contains(&[2, 10]) && tiles.contains(&[2, 11]),
        "both targets read back every page their pen-up reconstructs: {tiles:?} of {destinations} and {whole_tiles:?} of {whole_destinations}");
    let moved = blocked.iter().any(|(at, (_, pixels))| pixels.iter().enumerate().any(|(index, pixel)| {
        let [x, y] = [at[0] * PAGE_SIZE + index as u32 % PAGE_SIZE, at[1] * PAGE_SIZE + index as u32 / PAGE_SIZE];
        [x % 251, y % 239, (x + y) % 173].iter().zip(pixel).any(|(code, value)| (layer_core::color::RgbSpace::Srgb.decode(f64::from(*code) / 255.) as f32 - value).abs() > 0.05)
    }));
    assert!(moved, "the drag deforms the photo");
    let difference = blocked.iter().filter_map(|(at, (_, pixels))| whole.get(at).map(|(_, other)| pixels.iter().zip(other)))
        .flat_map(|pairs| pairs.flat_map(|(x, y)| (0..4).map(move |c| (x[c] - y[c]).abs()))).fold(0., f32::max);
    assert!(difference <= 1e-5, "the blocked pen-up reconstructs the pixels of one dispatch per tile, largest difference {difference}");
    let reconstructs = writes.len() as u64;
    let maps = counts.liquify_dispatches - reconstructs;
    let bound = maps.div_ceil(DISPATCHES_PER_PASS as u64) + reconstructs.div_ceil(DISPATCHES_PER_PASS as u64);
    assert!(counts.liquify_passes <= bound,
        "the pen-up encodes {maps} map and {reconstructs} reconstruct dispatches in {} compute passes, more than {bound}", counts.liquify_passes);
}

#[test]
fn a_stroke_that_fits_keeps_its_passes_and_dispatches() {
    let frames = |scale: f32| {
        let mut step=0u32;
        drag([1024, 768], scale, [200., 300.], |r, submit| {
            let before = (r.metrics().command_passes, crate::test_support::PassCounts::snapshot());
            submit(r);
            let counts=crate::test_support::PassCounts::snapshot().delta(before.1);
            if scale<1. {
                let plan=r.scale_display.as_ref().unwrap().plan;
                let x=200+90*step;
                let near=PixelRect::new(x.saturating_sub(2*PAGE_SIZE),0,(x+2*PAGE_SIZE+45).min(plan.extent[0]),plan.extent[1]);
                let reduced_page=u64::from(PAGE_SIZE>>plan.level).pow(2);
                let bound=page_coordinates(near).count() as u64*reduced_page+u64::from(PAGE_SIZE).pow(2);
                assert!(counts.composed_texels<=bound,"Fit frame {step} exceeds its brush neighborhood and one cell: {} > {bound}",counts.composed_texels);
            }
            step+=1;
            [r.metrics().command_passes-before.0,counts.liquify_dispatches]
        })
    };
    let fit=frames(0.25);
    assert_eq!(fit.iter().map(|frame|frame[1]).collect::<Vec<_>>(),[12,12,18,12,18,22,14],"every Fit frame retains its Liquify dispatch count");
    assert_eq!(&fit[1..],[[5,12],[6,18],[5,12],[5,18],[5,22],[5,14]],"Fit continuation frames retain their passes and dispatches");
    assert_eq!(frames(1.),[[6,16],[5,16],[6,20],[5,16],[5,24],[5,20],[4,8]],"native frames retain their passes and dispatches");
}

#[test]
fn a_contact_reconstructs_the_same_pixels_whatever_order_its_session_kept_its_originals_in() {
    let session = |history: bool, pressed: bool| {
        let mut canvas = Canvas::photo_of([6144, 3072], layer_core::color::SampleDepth::F32, 8192);
        canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 740.);
        if history { assert!(canvas.ovals([1. / 24., 1. / 12.], 1. / 64., 1), "the corner contact must end, not wait on {:?}", canvas.engine.backend().outstanding_terms()); }
        assert!(canvas.ovals([0.5; 2], 1. / 4., 1), "the first wide contact must end, not wait on {:?}", canvas.engine.backend().outstanding_terms());
        if pressed {
            let r = canvas.engine.backend();
            let unpinned = r.raster_tiers.raster.limit() - r.raster_tiers.raster.used() + r.paint_memory_bytes() - r.pinned_paint_bytes();
            let taken = canvas.take(unpinned - (1 << 20)).expect("the lane admits the bytes no edit pins");
            canvas.engine.backend_mut().commit_raster_working(taken);
            assert!(canvas.settle());
        }
        assert!(canvas.ovals([0.5 + 1. / 12., 0.5], 1. / 4., 1), "the second wide contact must end, not wait on {:?}", canvas.engine.backend().outstanding_terms());
        assert_eq!(canvas.refused, Vec::<u64>::new(), "every contact fits");
        canvas.contents()
    };
    let samples = |bytes: &[u8]| bytes.as_chunks::<4>().0.iter().map(|sample| f32::from_ne_bytes(*sample)).collect::<Vec<_>>();
    let roomy = session(false, false);
    for (history, pressed) in [(false, true), (true, false)] {
        let other = session(history, pressed);
        let errors = roomy.iter().flat_map(|(key, expected)| samples(expected).into_iter().zip(samples(&other[key])).map(|(a, b)| f64::from((a - b).abs()))).collect::<Vec<_>>();
        let (max, mean) = (errors.iter().copied().fold(0., f64::max), errors.iter().sum::<f64>() / errors.len() as f64);
        assert!(roomy.iter().all(|(key, expected)| other.get(key) == Some(expected)),
            "kept, rebuilt and shifted originals reconstruct the same pixels (history {history}, pressed {pressed}): max error {max:e}, mean error {mean:e} over {} samples", errors.len());
    }
}

fn fit_pen_up(each: &mut dyn FnMut(&WgpuRasterizer)) -> (WgpuRasterizer, BTreeSet<[u32; 2]>, BTreeSet<[u32; 2]>) {
    use crate::layer_tests::{dab, placement, preset_style};
    let extent = [2048, 1536];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut doc = placement::paint_document(extent, "Liquify pen-up");
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, y| [(x % 251) as u8, (y % 239) as u8, ((x + y) % 173) as u8, 255]));
    let target = placement::target(&doc);
    let view = layer_render::ViewState { width_px: extent[0] / 4, height_px: extent[1] / 4, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
    crate::test_support::submit_settled(&mut r, FramePacket { view, ..crate::test_support::packet(doc.scene(), extent) });
    let mut style = preset_style(layer_core::DefaultBrushPreset::LiquifyPush);
    style.liquify = Some(Arc::new(layer_core::liquify::Context::for_source(placement::paint(&doc), false)));
    const STEPS: usize = 5;
    let mut declared = BTreeMap::new();
    for step in 0..=STEPS {
        let mut real = dab([0.; 4]);
        real.center = layer_core::Point { x: 500. + 200. * step as f32, y: 700. + 40. * step as f32 };
        real.radii = [140.; 2];real.motion = [40., 10.];real.material[3] = 1.;
        let mut predicted = real;predicted.center.x += 45.;
        let dabs = [real, predicted];
        let mut persistent = crate::test_support::dab_batch(target, style.clone(), real.bounds());
        persistent.stroke_id = StrokeId(61);persistent.stroke_start = step == 0;persistent.stroke_end = step == STEPS;
        let mut preview = crate::test_support::dab_batch(target, style.clone(), predicted.bounds());
        preview.stroke_id = StrokeId(61);preview.kind = DabBatchKind::Preview;preview.stroke_start = false;preview.stroke_end = false;preview.first_dab = 1;
        let batches = [persistent, preview];
        if step == STEPS { placement::paint_mut(&mut doc).raster = layer_core::raster::RasterRevision::pending(); }
        let count = if step == STEPS { 1 } else { 2 };
        let packet = FramePacket { view, composite_all: false, dabs: &dabs[..count], dab_batches: &batches[..count], ..crate::test_support::packet(doc.scene(), extent) };
        let mut plans = brush_tiles::plan_packet(packet, |target| packet.scene.target_extent(target)).unwrap();
        Liquify::extend_required_plans(&r, packet, &mut plans);
        declared.clear();
        Liquify::required_sources(&r, packet, &plans, &mut declared);
        crate::test_support::submit_ready(&mut r, packet).unwrap();
        each(&r);
    }
    let restore = r.restore_preflight.as_ref().unwrap();
    let mut read = declared.remove(&target).unwrap_or_default();
    read.extend(restore.outputs().iter().filter_map(|(at, output)| match output { raster::staging::Output::Color(c) if *at == target => Some(*c), _ => None }));
    let held = restore.dependencies().iter().filter(|(at, _)| *at == target).flat_map(|(_, coordinates)| coordinates.iter().copied()).collect();
    (r, read, held)
}

#[test]
fn a_liquify_pen_up_holds_only_the_pages_it_reads_or_writes() {
    let (_, read, held) = fit_pen_up(&mut |_| {});
    let unread = held.difference(&read).copied().collect::<Vec<_>>();
    assert!(!read.is_empty() && unread.is_empty(), "pen-up holds pages the contact neither reads nor writes: {unread:?}");
}

#[test]
fn a_finished_contact_leaves_every_original_for_other_edits_to_take() {
    let (r, ..) = fit_pen_up(&mut |_| {});
    let atlases = r.liquify.as_ref().unwrap().sessions.iter().filter_map(Weak::upgrade)
        .map(|session| session.lock().unwrap().atlases.iter().flatten().count() as u64).sum::<u64>();
    assert!(atlases > 0 && r.idle_original_bytes() == atlases * ORIGINAL_ATLAS_BYTES,
        "after pen-up no frame reads the contact's {atlases} atlases, but only {} B of them can be taken", r.idle_original_bytes());
}

#[test]
fn a_live_fit_contact_captures_each_original_once_while_the_lane_takes_every_idle_original() {
    use crate::layer_tests::{dab, placement, preset_style};
    const PATH: [f32; 9] = [400., 700., 1000., 1300., 1600., 1300., 1000., 700., 400.];
    let extent = [2048, 1536];
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut doc = placement::paint_document(extent, "Liquify live originals");
    placement::set_source(&mut doc, layer_core::color::source::rgba8_source(extent, |x, y| [(x % 251) as u8, (y % 239) as u8, ((x + y) % 173) as u8, 255]));
    let target = placement::target(&doc);
    let view = layer_render::ViewState { width_px: extent[0] / 4, height_px: extent[1] / 4, document_to_surface: [0.25, 0., 0., 0.25, 0., 0.] };
    crate::test_support::submit_settled(&mut r, FramePacket { view, ..crate::test_support::packet(doc.scene(), extent) });
    let mut style = preset_style(layer_core::DefaultBrushPreset::LiquifyPush);
    style.liquify = Some(Arc::new(layer_core::liquify::Context::for_source(placement::paint(&doc), false)));
    let (mut captured, mut repeated) = (BTreeSet::new(), Vec::new());
    for (step, x) in PATH.into_iter().enumerate() {
        let end = step + 1 == PATH.len();
        let mut real = dab([0.; 4]);
        real.center = layer_core::Point { x, y: 700. };real.radii = [140.; 2];real.motion = [40., 10.];real.material[3] = 1.;
        let mut predicted = real;predicted.center.x += 45.;
        let dabs = [real, predicted];
        let mut persistent = crate::test_support::dab_batch(target, style.clone(), real.bounds());
        persistent.stroke_id = StrokeId(67);persistent.stroke_start = step == 0;persistent.stroke_end = end;
        let mut preview = crate::test_support::dab_batch(target, style.clone(), predicted.bounds());
        preview.stroke_id = StrokeId(67);preview.kind = DabBatchKind::Preview;preview.stroke_start = false;preview.stroke_end = false;preview.first_dab = 1;
        let batches = [persistent, preview];
        if end { placement::paint_mut(&mut doc).raster = layer_core::raster::RasterRevision::pending(); }
        let sent = if end { 1 } else { 2 };
        let packet = FramePacket { view, composite_all: false, dabs: &dabs[..sent], dab_batches: &batches[..sent], ..crate::test_support::packet(doc.scene(), extent) };
        let (submitted, visits) = crate::test_support::liquify_tiles(|| crate::test_support::submit_ready(&mut r, packet));
        submitted.unwrap();
        repeated.push(visits.iter().filter(|((visit, _), _)| *visit == crate::test_support::LiquifyVisit::Capture)
            .map(|((_, at), count)| *count as usize - usize::from(captured.insert(*at))).sum::<usize>());
        if !end {
            Liquify::required_sources(&r, FramePacket { view, ..crate::test_support::packet(doc.scene(), extent) }, &[], &mut BTreeMap::new());
            crate::test_support::evict_published_pages(&mut r);
        }
    }
    assert!(!captured.is_empty() && repeated.iter().all(|count| *count == 0),
        "no frame copies or reduces an original the contact already captured, whatever a preflight plans and the lane takes: {repeated:?} repeated captures per frame over {} tiles", captured.len());
    let atlases = |r: &WgpuRasterizer| r.liquify.as_ref().unwrap().sessions.iter().filter_map(Weak::upgrade)
        .map(|session| session.lock().unwrap().atlases.iter().flatten().count() as u64).sum::<u64>();
    let held = atlases(&r);
    assert!(held > 0 && r.idle_original_bytes() == held * ORIGINAL_ATLAS_BYTES,
        "pen-up leaves all {held} of the contact's atlases for other edits to take, not {} B", r.idle_original_bytes());
    crate::test_support::evict_published_pages(&mut r);
    assert!(atlases(&r) == 0 && r.idle_original_bytes() == 0, "the lane takes every original of the finished contact");
}

#[test]
fn a_sessions_idle_originals_stay_counted_from_open_to_close() {
    let counted = |r: &WgpuRasterizer| r.liquify.as_ref().map_or([0; 2], |liquify| [liquify.idle_original_bytes(), liquify.walked_idle_original_bytes()]);
    let mut steps = Vec::new();
    let (r, ..) = fit_pen_up(&mut |r: &WgpuRasterizer| steps.push(counted(r)));
    steps.push(counted(&r));
    assert!(steps.iter().all(|[kept, walked]| kept == walked) && steps.last().unwrap()[0] > 0,
        "from the session's first frame to pen-up its idle originals match a walk of every session: {steps:?}");
    let liquify = r.liquify.as_ref().unwrap();
    let (idle, sessions) = (liquify.idle.clone(), liquify.sessions.clone());
    drop(r);
    assert!(sessions.iter().all(|session| session.strong_count() == 0) && idle.load(Ordering::SeqCst) == 0,
        "a closed session leaves no idle originals: {} B", idle.load(Ordering::SeqCst));
}

#[test]
fn the_pinned_paint_figure_matches_a_full_walk_through_strokes_evictions_undo_and_restore() {
    let mut canvas = Canvas::photo(1024);
    let mut evicted = 0;
    let mut exact = |canvas: &mut Canvas, step: &str| {
        let r = canvas.engine.backend_mut();
        let paint = r.paint_memory_bytes();
        let [kept, after] = r.memory_pass(|r| {
            let kept = [r.pinned_paint_bytes(), r.walked_pinned_paint_bytes()];
            let mut encoder = crate::submission::CommandEncoder::new(&r.device, &Default::default());
            r.evict_raster(u64::MAX, &[], &[], &mut encoder);
            if encoder.has_work() { r.last_submission = encoder.submit(&r.queue); }
            [kept, [r.pinned_paint_bytes(), r.walked_pinned_paint_bytes()]]
        });
        evicted += paint.saturating_sub(r.paint_memory_bytes());
        assert!(kept[0] == kept[1] && after[0] == after[1], "{step}: the pinned paint figure before {kept:?} and after {after:?} an eviction in one pass matches a full walk");
    };
    canvas.brush(layer_core::DefaultBrushPreset::LoadedOil, 200.);
    assert!(canvas.ovals([0.3, 0.5], 1. / 16., 1), "the painted stroke must end");
    exact(&mut canvas, "after a stroke");
    canvas.brush(layer_core::DefaultBrushPreset::LiquifyPush, 200.);
    assert!(canvas.ovals([0.6, 0.5], 1. / 16., 1), "the Liquify contact must end");
    exact(&mut canvas, "after a Liquify contact");
    assert!(canvas.engine.undo().unwrap() && canvas.settle());
    exact(&mut canvas, "after Undo");
    assert!(canvas.engine.redo().unwrap() && canvas.settle());
    exact(&mut canvas, "after Redo restores the contact");
    assert!(evicted > 0, "the passes evicted pages and originals");
}

fn fill_lane(r: &mut WgpuRasterizer) -> Vec<crate::residency::Reservation> {
    let mut held = Vec::new();
    loop {
        let before = held.len();
        for bytes in [64 << 20, 4 << 20, 256 << 10, 16 << 10] {
            while let Ok(taken) = r.admit_raster_working(bytes,crate::frame_demand::Allowance::Fresh) { held.push(taken); }
        }
        r.wait_idle().unwrap();
        if held.len() == before { return held; }
    }
}

#[test]
fn a_closing_packet_cannot_overcommit_new_raster_outputs() {
    use crate::layer_tests::{dab, placement};
    use crate::test_support::{dab_batch, packet, submit_ready, submit_settled};
    let paint = |pressed: bool, draw_suffix: bool| {
        let extent = [4096, 2048];
        let mut doc = placement::paint_document(extent, "Closing without new room");
        let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(1024 << 20), ..Default::default() }).unwrap();
        let target = placement::target(&doc);
        submit_settled(&mut r, packet(doc.scene(), extent));
        let style = crate::tests::test_style(BrushExecution::Dry);
        let mut prefix = dab([0.2, 0.4, 0.6, 0.8]);
        prefix.center = layer_core::Point { x: 256., y: 512. };
        let start = DabBatch { stroke_end: false, ..dab_batch(target, style.clone(), prefix.bounds()) };
        submit_ready(&mut r, FramePacket { dabs: &[prefix], dab_batches: &[start], composite_all: false, ..packet(doc.scene(), extent) }).unwrap();
        assert!(r.drawn.prefix().is_some(), "the stroke has an already-submitted prefix");
        submit_ready(&mut r, FramePacket { composite_all: false, ..packet(doc.scene(), extent) }).unwrap();
        let held = if pressed { fill_lane(&mut r) } else { Vec::new() };
        let budget = r.factory.memory_budget().clone();
        let pins = || { budget.flush_reports(); budget.snapshot().devices[0].pinned_bytes };
        let before = pins();
        let paint_before = r.pinned_paint_bytes();
        placement::paint_mut(&mut doc).raster = layer_core::raster::RasterRevision::pending();
        let revision = placement::paint(&doc).raster.clone();
        if draw_suffix {
            assert!(!pressed || !held.is_empty(), "the remaining device room is pinned");
            let mut suffix = dab([0.8, 0.1, 0.2, 1.]);
            suffix.center = layer_core::Point { x: 3072., y: 1024. }; suffix.radii = [2600.; 2];
            let end = DabBatch { stroke_start: false, first_stroke_dab: 1, ..dab_batch(target, style.clone(), suffix.bounds()) };
            let result = submit_ready(&mut r, FramePacket { dabs: &[suffix], dab_batches: &[end], composite_all: false, ..packet(doc.scene(), extent) });
            if pressed {
                assert!(matches!(result, Err(GpuRasterError::StrokeMemory)), "new outputs on a lift must be refused when the device room cannot fit them: {result:?}");
                r.wait_idle().unwrap();
                r.publish_memory();
                assert!(r.pinned_paint_bytes() <= paint_before, "the refused group cannot pin new paint");
                assert!(pins() <= before, "the refused group cannot increase pinned device bytes");
            } else {
                result.expect("a lift whose new outputs fit completes normally");
            }
        }
        if !draw_suffix || pressed {
            let close = DabBatch { stroke_start: false, dab_count: 0, first_stroke_dab: 1, ..dab_batch(target, style, layer_core::Rect::EMPTY) };
            submit_ready(&mut r, FramePacket { dab_batches: &[close], composite_all: false, ..packet(doc.scene(), extent) }).expect("the submitted prefix can close even with the lane pinned");
        }
        let idle = FramePacket { composite_all: false, ..packet(doc.scene(), extent) };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while revision.try_data().is_none() {
            assert!(std::time::Instant::now() < deadline, "the prior prefix must publish");
            r.wait_idle().unwrap();
            r.poll_pending(idle.view).unwrap();
            if r.can_submit() { let _ = r.submit_when_ready(idle, None); }
        }
        drop(held);
        revision.wait_data().unwrap().tiles.iter().map(|(key, tile)| (*key, tile.wait_backing().unwrap().decode_on_worker().unwrap())).collect::<Contents>()
    };
    let expected = paint(false, false);
    assert!(!expected.is_empty());
    let fitting = paint(false, true);
    assert!(fitting != expected, "the fitting lift commits its fresh dab");
    assert!(paint(true, true) == expected, "the refused suffix commits exactly the already-submitted raster pixels");
}

#[test]
fn a_committed_edit_captures_its_pages_while_pinned_data_fills_the_lane() {
    use crate::layer_tests::{dab, placement};
    use layer_render::{CanvasRenderer, FrameDemand};
    let paint = |full: bool| {
        let extent = [4096, 2048];
        let mut doc = placement::paint_document(extent, "Capture without room");
        let mut r = crate::memory::memory_tests::renderer(doc.composition().color,
            layer_core::DeviceMemoryFacts { budget_bytes: Some(1024 << 20), ..Default::default() }).unwrap();
        let target = placement::target(&doc);
        crate::test_support::submit_settled(&mut r, crate::test_support::packet(doc.scene(), extent));
        let style = crate::tests::test_style(BrushExecution::Dry);
        let stroke = |step: usize| {
            let mut stamp = dab([0.2, 0.4, 0.6, 0.8]);
            stamp.center = layer_core::Point { x: 512. + 1024. * (step.min(7) % 4) as f32, y: 512. + 1024. * (step.min(7) / 4) as f32 };stamp.radii = [700.; 2];
            let mut batch = crate::test_support::dab_batch(target, style.clone(), stamp.bounds());
            batch.stroke_id = StrokeId(77);batch.stroke_start = step == 0;batch.stroke_end = step == 8;
            (stamp, batch)
        };
        for step in 0..8 {
            let (stamp, batch) = stroke(step);
            crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[stamp], dab_batches: &[batch], composite_all: false, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();
        }
        crate::test_support::submit_ready(&mut r, FramePacket { composite_all: false, ..crate::test_support::packet(doc.scene(), extent) }).unwrap();
        let held = if full { fill_lane(&mut r) } else { Vec::new() };
        placement::paint_mut(&mut doc).raster = layer_core::raster::RasterRevision::pending();
        let revision = placement::paint(&doc).raster.clone();
        let (signal, woken) = std::sync::mpsc::channel();
        r.set_preparation_wake(Arc::new(move || { let _ = signal.send(()); }));
        let (stamp, batch) = stroke(8);
        crate::test_support::submit_ready(&mut r, FramePacket { dabs: &[stamp], dab_batches: &[batch], composite_all: false, ..crate::test_support::packet(doc.scene(), extent) })
            .expect("the committing frame submits");
        let idle = FramePacket { composite_all: false, ..crate::test_support::packet(doc.scene(), extent) };
        let drive = |r: &mut WgpuRasterizer, done: &dyn Fn(&WgpuRasterizer) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while !done(r) {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                assert!(!remaining.is_zero(), "the capture must finish within its deadline (full {full})");
                let _screen_check = r.next_frame();
                if r.next_frame() == FrameDemand::Wait {
                    assert!(woken.recv_timeout(remaining).is_ok(), "the renderer stopped asking for frames (full {full}) while {:?} were outstanding", r.outstanding_terms());
                    continue;
                }
                r.poll_pending(idle.view).unwrap();
                if r.can_submit() && let std::task::Poll::Ready(result) = r.submit_when_ready(idle, None) { result.unwrap(); }
            }
        };
        drive(&mut r, &|_| revision.try_data().is_some());
        drop(held);
        drive(&mut r, &|r| r.next_frame() == FrameDemand::Wait && r.settled());
        revision.wait_data().unwrap().tiles.iter().map(|(key, tile)| (*key, tile.wait_backing().unwrap().decode_on_worker().unwrap())).collect::<Contents>()
    };
    let (pressed, roomy) = (paint(true), paint(false));
    assert!(roomy.len() >= 100 && pressed == roomy, "an edit captured past a full lane stores the pixels of one captured with room ({} tiles)", roomy.len());
}
