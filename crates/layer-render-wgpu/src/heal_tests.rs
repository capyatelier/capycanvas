//! Healing oracles through the real engine: the healed copy keeps its
//! source's texture and takes the tone around the stroke, Spot Healing finds a
//! patch like the surroundings, and pen-up healing replays exactly.
use super::*;
use layer_core::{CloneSource, DefaultBrushPreset, default_brush};

const EXTENT: [u32; 2] = [1024, 512];

fn encode(linear: f32) -> u8 {
    let c = linear.clamp(0., 1.);
    let v = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1. / 2.4) - 0.055 };
    (v * 255.).round() as u8
}

fn noise(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    (h & 0xffff) as f32 / 65535. * 2. - 1.
}

fn grey(v: f32) -> [u8; 4] {
    let c = encode(v);
    [c, c, c, 255]
}

fn photo(pixel: impl Fn(u32, u32) -> [u8; 4]) -> Document { photo_document(EXTENT, pixel) }

fn healer(doc: Document, preset: DefaultBrushPreset, diameter: f32, feedback: bool) -> (InputProducer<PenEvent>, CanvasEngine<WgpuRasterizer>) {
    let extent = doc.composition().size;
    let r = WgpuRasterizer::new_native_headless(doc.composition().color).unwrap();
    let (input, consumer) = input_queue(256);
    let mut engine = CanvasEngine::new(r, doc, consumer, view(extent), ViewTransform::IDENTITY).unwrap();
    engine
        .set_brush(BrushSnapshot { diameter, hardness: 1., opacity: 1., mappings: Arc::from([]), ..default_brush(preset) })
        .unwrap();
    engine.set_instant_feedback(InstantFeedbackConfig { enabled: feedback, ..Default::default() }).unwrap();
    engine.set_retouch(Some(RetouchSource::References));
    flush(&mut engine);
    (input, engine)
}

#[test]
#[ignore = "24 MP physical GPU memory measurement"]
fn broad_spot_healing_has_bounded_memory() {
    let extent = [6000, 4000];
    let mut doc = document(extent);
    set_blend(&mut doc, layer_core::BlendSpace::Perceptual);
    let (mut input, mut engine) = healer(doc, DefaultBrushPreset::SpotHealingBrush, 512., false);
    let mut fit = view(extent);
    fit.width_px = 1500;
    fit.height_px = 1000;
    fit.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
    engine.set_view(fit, ViewTransform { revision: 1, surface_to_document: [4., 0., 0., 4., 0., 0.] });
    flush(&mut engine);
    engine.backend_mut().wait_idle().unwrap();
    let device = engine.backend().device.clone();
    let allocated = |device: &wgpu::Device| device.generate_allocator_report().unwrap().allocations.iter().map(|a| a.size).sum::<u64>();
    let before = allocated(&device);
    let started = std::time::Instant::now();
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let done = finished.clone();
    let monitor = std::thread::spawn(move || {
        let mut peak = before;
        while !done.load(std::sync::atomic::Ordering::Acquire) {
            peak = peak.max(allocated(&device));
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        peak
    });
    for step in 0..=120 {
        let angle = step as f32 * std::f32::consts::TAU / 120.;
        let phase = if step == 0 { PenPhase::Down } else if step == 120 { PenPhase::Up } else { PenPhase::Move };
        let mut event = pen(step + 1, phase, [750. + 450. * angle.cos(), 500. + 280. * angle.sin()], SampleFlags::PRIMARY);
        event.view_revision = 1;
        draw(&mut engine, &mut input, event);
        engine.backend_mut().wait_idle().unwrap();
    }
    flush(&mut engine);
    engine.backend_mut().wait_idle().unwrap();
    finished.store(true, std::sync::atomic::Ordering::Release);
    let peak = monitor.join().unwrap();
    eprintln!("broad spot heal: {:.1} ms, before {:.1} MiB, peak {:.1} MiB, after {:.1} MiB, {:?}",
        started.elapsed().as_secs_f64() * 1000., before as f64 / 1048576., peak as f64 / 1048576.,
        allocated(&engine.backend().device) as f64 / 1048576., counts(&engine));
    assert_eq!(counts(&engine).heals, 1);
    assert!(peak <= before + (1024 << 20), "healing scratch exceeds one GiB");
}

fn source_at(engine: &mut CanvasEngine<WgpuRasterizer>, x: f32, y: f32) {
    engine.set_clone_source(CloneSource { point: Some(Point { x, y }), ..CloneSource::default() });
}

#[test]
fn a_heal_whose_tone_reads_pixels_a_cold_donor_left_behind_is_not_complete() {
    let (mut fixture, style) = cold_clone([384., 0.]);
    committed_miss(&mut fixture, &style);
    let (r, packet) = fixture.frame();
    r.retouch.as_mut().unwrap().take_miss();
    let retouch = Retouch { source: RetouchSource::References, references: Arc::new([TARGET_USE].into()), offset: [384., 0.], ..Default::default() };
    r.prepare_retouch(Some(&RetouchPreparation { execution: layer_core::BrushExecution::Heal, target: PHOTO, retouch: retouch.clone(), points: Vec::new() }));
    crate::test_support::submit_settled(r, packet);
    let mut heal = crate::layer_tests::preset_style(DefaultBrushPreset::HealingBrush);
    heal.retouch = Some(retouch);
    let dab = clone_dab(96., 96.);
    let stroke = DabBatch { stroke_id: layer_core::StrokeId(2), ..crate::test_support::dab_batch(PHOTO, heal, dab.bounds()) };
    crate::test_support::submit_settled(r, FramePacket { dabs: std::slice::from_ref(&dab), dab_batches: std::slice::from_ref(&stroke), composite_all: false, ..packet });
    assert_eq!(r.retouch.as_ref().unwrap().counts.heals, 1);
    assert!(!committed_complete(r, PHOTO, [0, 0]), "a heal whose tone reads the committed dab's missing pixels under a clean destination is not complete");
}

#[test]
fn spot_healing_batches_resident_candidates_across_pages() {
    let (mut input, mut engine) = healer(document([2048, 1024]), DefaultBrushPreset::SpotHealingBrush, 512., false);
    for step in 0..20 {
        draw(&mut engine, &mut input, pen(step + 1, if step == 0 { PenPhase::Down } else { PenPhase::Move },
            [600. + step as f32 * 40., 450. + step as f32 * 8.], SampleFlags::PRIMARY));
    }
    for page in &mut engine.backend_mut().paint_layers.iter_mut().find(|l| l.id == TARGET).unwrap().pages {
        if let Some(secondary) = page.secondary.take() {
            if page.active_secondary { page.primary = secondary; page.primary_needs_clear = false; }
            page.active_secondary = false;
        }
    }
    let before = engine.backend().metrics.command_passes;
    draw(&mut engine, &mut input, pen(21, PenPhase::Up, [1360., 602.], SampleFlags::PRIMARY));
    let pages = &engine.backend().paint_layers.iter().find(|l| l.id == TARGET).unwrap().pages;
    assert!(pages.iter().filter(|p| p.secondary.is_some()).count() < pages.len(), "pen-up allocates every Healing destination before its batch");
    crate::test_support::wait_until("the heal settles", || {
        if counts(&engine).heals != 0 { return Ok(()); }
        engine.render_frame().unwrap();
        Err(())
    });
    let passes = engine.backend().metrics.command_passes - before;
    flush(&mut engine);
    assert_eq!(counts(&engine).heals, 1);
    let pages = target_coordinates(engine.backend()).len() as u64;
    assert!(pages >= 12);
    assert!(passes <= 6 * pages + 80, "{passes} passes for {pages} pages");
}

fn mean(values: &[f32]) -> f32 {
    values.iter().sum::<f32>() / values.len() as f32
}

fn variance(values: &[f32]) -> f32 {
    let m = mean(values);
    values.iter().map(|v| (v - m) * (v - m)).sum::<f32>() / values.len() as f32
}

/// Each value less the mean of its 5 x 5 neighborhood.
fn high_pass(value: impl Fn(u32, u32) -> f32, points: &[(u32, u32)]) -> Vec<f32> {
    points
        .iter()
        .map(|&(x, y)| {
            let mut sum = 0.;
            for dy in 0..5 {
                for dx in 0..5 {
                    sum += value(x + dx - 2, y + dy - 2);
                }
            }
            value(x, y) - sum / 25.
        })
        .collect()
}

fn correlation(a: &[f32], b: &[f32]) -> f32 {
    let (ma, mb) = (mean(a), mean(b));
    let covariance: f32 = a.iter().zip(b).map(|(a, b)| (a - ma) * (b - mb)).sum();
    covariance / (variance(a) * variance(b)).sqrt() / a.len() as f32
}

/// Noise on 0.3 grey left of x = 512, a 0.6 to 0.8 vertical gradient right.
fn texture_and_gradient(x: u32, y: u32) -> f32 {
    if x < 512 { 0.3 + 0.08 * noise(x, y) } else { 0.6 + 0.2 * y as f32 / EXTENT[1] as f32 }
}

#[test]
fn healing_keeps_the_source_texture_and_takes_the_destination_tone() {
    for blend_space in layer_core::BlendSpace::ALL {
        heals_texture_and_tone(blend_space);
    }
}

fn heals_texture_and_tone(blend_space: layer_core::BlendSpace) {
    let mut doc = photo(|x, y| grey(texture_and_gradient(x, y)));
    set_blend(&mut doc, blend_space);
    let (mut input, mut engine) = healer(doc, DefaultBrushPreset::HealingBrush, 64., false);
    source_at(&mut engine, 150., 256.);
    stroke(&mut engine, &mut input, 1, [600., 256.], [880., 256.]);
    let healed = pixels(engine.backend_mut(), TARGET);
    let decoded = |x: u32, y: u32| linear(encode(texture_and_gradient(x, y)));
    let offset = -450;
    let interior: Vec<(u32, u32)> = (640..840).flat_map(|x| (244..=268).map(move |y| (x, y))).collect();
    assert!(interior.iter().all(|&(x, y)| healed(x, y)[3] > 0.999), "the interior is fully healed");
    for x0 in (640..832).step_by(16) {
        let block: Vec<_> = (x0..x0 + 16).flat_map(|x| (248..264).map(move |y| (x, y))).collect();
        let got = mean(&block.iter().map(|&(x, y)| healed(x, y)[1]).collect::<Vec<_>>());
        let wanted = mean(&block.iter().map(|&(x, y)| decoded(x, y)).collect::<Vec<_>>());
        assert!((got - wanted).abs() < 0.01, "{blend_space:?} block at {x0}: mean {got} against the destination's {wanted}");
    }
    let result = high_pass(|x, y| healed(x, y)[1], &interior);
    let source = high_pass(|x, y| decoded((x as i32 + offset) as u32, y), &interior);
    let r = correlation(&result, &source);
    assert!(r > 0.9, "{blend_space:?}: the healed texture follows its source: correlation {r}");
    assert_eq!(counts(&engine).heals, 1);
}

#[test]
fn healing_pen_up_refreshes_every_painted_display_page() {
    for preset in [DefaultBrushPreset::HealingBrush, DefaultBrushPreset::SpotHealingBrush] {
        let doc = photo(|x, y| grey(texture_and_gradient(x, y)));
        let (mut input, mut engine) = healer(doc, preset, 64., false);
        let mut fit = view(EXTENT);
        fit.document_to_surface = [0.25, 0., 0., 0.25, 0., 0.];
        engine.set_view(fit, ViewTransform { revision: 1, surface_to_document: [4., 0., 0., 4., 0., 0.] });
        source_at(&mut engine, 150., 256.);
        for i in 0..9 {
            let phase = if i == 0 { PenPhase::Down } else if i == 8 { PenPhase::Up } else { PenPhase::Move };
            let mut event = pen(i + 1, phase, [(580. + i as f32 * 40.) * 0.25, 64.], SampleFlags::PRIMARY);
            event.view_revision = 1;
            draw(&mut engine, &mut input, event);
        }
        flush(&mut engine);
        assert_eq!(counts(&engine).heals, 1);
        let r = engine.backend();
        let cache = r.scale_display.as_ref().unwrap();
        assert_eq!(cache.plan.level, 2);
        let (output, width) = (crate::test_support::float_pixels(r, cache.texture()), cache.plan.size[0]);
        let healed = pixels(engine.backend_mut(), TARGET);
        for y in 62..66 {
            for x in 152..180 {
                let mut expected = [0.; 4];
                for dy in 0..4 { for dx in 0..4 {
                    let p = healed(x * 4 + dx, y * 4 + dy);
                    assert!(p[3] > 0.999);
                    for c in 0..4 { expected[c] += p[c] / 16.; }
                }}
                let actual = output[(y * width + x) as usize];
                assert!(close(actual, expected), "{preset:?} ({x},{y}): displayed {actual:?}, healed {expected:?}");
            }
        }
    }
}

#[test]
fn abandoning_a_heal_resolves_its_pending_revision() {
    let (mut input, mut engine) = healer(photo(|x, y| grey(texture_and_gradient(x, y))), DefaultBrushPreset::HealingBrush, 64., false);
    source_at(&mut engine, 150., 256.);
    draw(&mut engine, &mut input, pen(1, PenPhase::Down, [600., 256.], SampleFlags::PRIMARY));
    draw(&mut engine, &mut input, pen(2, PenPhase::Up, [620., 256.], SampleFlags::PRIMARY));
    let root = engine.document().target_raster(TARGET).unwrap().clone();
    assert!(root.try_data().is_none());
    drop(engine);
    assert!(root.try_data().is_some_and(|data| data.is_err()));
}

#[test]
fn a_settling_heal_waits_on_its_wakes_instead_of_frames() {
    let (mut input, mut engine) = healer(photo(|x, y| grey(texture_and_gradient(x, y))), DefaultBrushPreset::HealingBrush, 64., false);
    let (wake, woken) = std::sync::mpsc::channel();
    let wake = std::sync::Mutex::new(wake);
    engine.backend_mut().set_preparation_wake(Arc::new(move || { let _ = wake.lock().unwrap().send(()); }));
    source_at(&mut engine, 150., 256.);
    for i in 0..9 {
        let phase = if i == 0 { PenPhase::Down } else if i == 8 { PenPhase::Up } else { PenPhase::Move };
        draw(&mut engine, &mut input, pen(i + 1, phase, [580. + i as f32 * 40., 256.], SampleFlags::PRIMARY));
    }
    assert!(engine.backend().has_pending_submission());
    let mut frames = 0;
    while engine.backend().has_pending_submission() {
        match engine.frame_demand() {
            layer_render::FrameDemand::Wait => {
                woken.recv_timeout(std::time::Duration::from_secs(10)).expect("the heal's GPU work wakes its owner");
            }
            layer_render::FrameDemand::Work => {}
            demand => panic!("a settling heal asked for polling frames after {frames} frames: {demand:?}"),
        }
        engine.render_frame().unwrap();
        frames += 1;
        assert!(frames < 1000, "the heal did not settle");
    }
    assert!(engine.document().target_raster(TARGET).unwrap().try_data().is_some_and(|data| data.is_ok()));
}

#[test]
fn a_heal_marks_its_last_samples_on_the_settlement_that_draws_them() {
    let (mut input, mut engine) = healer(photo(|x, y| grey(texture_and_gradient(x, y))), DefaultBrushPreset::HealingBrush, 64., false);
    source_at(&mut engine, 150., 256.);
    engine.observe_ink(true);
    for i in 0..7 {
        let phase = if i == 0 { PenPhase::Down } else { PenPhase::Move };
        draw(&mut engine, &mut input, pen(i + 1, phase, [580. + i as f32 * 40., 256.], SampleFlags::PRIMARY));
    }
    let live = engine.backend_mut().take_composed_ink().mark;
    assert!(live.is_some_and(|ink| ink.through_ns < 64_000_000), "{live:?}");
    input.push(pen(8, PenPhase::Move, [860., 256.], SampleFlags::PRIMARY)).unwrap();
    draw(&mut engine, &mut input, pen(9, PenPhase::Up, [880., 256.], SampleFlags::PRIMARY));
    assert!(engine.backend().has_pending_submission());
    let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
    while engine.backend().has_pending_submission() {
        let settling = engine.backend_mut().take_composed_ink();
        assert!(settling.mark == live && settling.final_stroke.is_none(), "the stroke end stays hidden until its heal settles: {settling:?}");
        assert!(std::time::Instant::now() < deadline, "the heal settles");
        engine.render_frame().unwrap();
    }
    let settled = engine.backend_mut().take_composed_ink();
    assert_eq!(settled.mark.map(|ink| (ink.stroke, ink.through_ns)), live.map(|ink| (ink.stroke, 64_000_000)));
    assert_eq!(settled.final_stroke, live.map(|ink| ink.stroke), "the settlement carries the stroke's final paint");
}

#[test]
fn a_settlement_is_timed_from_its_own_turn() {
    let (mut input, mut engine) = healer(photo(|x, y| grey(texture_and_gradient(x, y))), DefaultBrushPreset::HealingBrush, 64., false);
    source_at(&mut engine, 150., 256.);
    for i in 0..9 {
        let phase = if i == 0 { PenPhase::Down } else if i == 8 { PenPhase::Up } else { PenPhase::Move };
        draw(&mut engine, &mut input, pen(i + 1, phase, [580. + i as f32 * 40., 256.], SampleFlags::PRIMARY));
    }
    assert!(engine.backend().has_pending_submission());
    let earlier = std::time::Duration::from_secs(10);
    let deadline = std::time::Instant::now() + crate::READBACK_TIMEOUT;
    while engine.backend().has_pending_submission() {
        assert!(std::time::Instant::now() < deadline, "the heal settles");
        let r = engine.backend_mut();
        r.ready_since = web_time::Instant::now().checked_sub(earlier);
        r.poll_pending(view(EXTENT)).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let span = std::time::Duration::from_nanos(engine.backend().wet.newest_cpu_ns().unwrap());
    assert!(span < earlier, "an earlier turn's start is not settlement time: {span:?}");
}

#[test]
fn settling_preserves_sources_while_navigation_and_queued_paint_wait_for_publication() {
    for preset in [DefaultBrushPreset::HealingBrush, DefaultBrushPreset::SpotHealingBrush] {
        let doc = photo(|x, y| grey(texture_and_gradient(x, y)));
        let (mut input, mut engine) = healer(doc, preset, 64., false);
        source_at(&mut engine, 150., 256.);
        for i in 0..9 {
            let phase = if i == 0 { PenPhase::Down } else if i == 8 { PenPhase::Up } else { PenPhase::Move };
            draw(&mut engine, &mut input, pen(i + 1, phase, [580. + i as f32 * 40., 256.], SampleFlags::PRIMARY));
        }
        assert!(engine.backend().has_pending_submission());
        assert!(!engine.backend().can_submit());
        assert!(engine.can_undo());
        assert!(engine.raster_backing_pending());
        let history = (engine.checkpoint(), engine.can_undo(), engine.can_redo());
        let root = engine.document().target_raster(TARGET).unwrap().clone();
        assert!(root.try_data().is_none());
        assert!(matches!(engine.undo(), Err(layer_core::DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit"))));
        assert_eq!((engine.checkpoint(), engine.can_undo(), engine.can_redo()), history);
        assert_eq!(engine.document().target_raster(TARGET), Some(&root));
        assert!(root.try_data().is_none());
        engine.set_brush(BrushSnapshot { diameter: 8., ..default_brush(DefaultBrushPreset::GPen) }).unwrap();
        engine.set_retouch(None);
        for event in [pen(20, PenPhase::Down, [700., 300.], SampleFlags::PRIMARY), pen(21, PenPhase::Up, [710., 300.], SampleFlags::PRIMARY)] {
            input.push(event).unwrap();
            engine.capture_queued_contact(event);
        }
        let consumed = engine.metrics().input_events;
        for revision in 1..80 {
            let mut moved = view(EXTENT);
            moved.document_to_surface[4] = revision as f32;
            engine.set_view(moved, ViewTransform { revision, surface_to_document: [1., 0., 0., 1., -(revision as f32), 0.] });
            engine.render_frame().unwrap();
            assert_eq!(engine.metrics().input_events, consumed);
            assert!(root.try_data().is_none());
        }
        flush(&mut engine);
        assert!(root.try_data().is_some_and(|data| data.is_ok()));
        assert_eq!(engine.metrics().committed_strokes, 2);
        assert!(engine.undo().unwrap());
        flush(&mut engine);
        assert!(engine.undo().unwrap());
        flush(&mut engine);
        assert!(engine.redo().unwrap());
        flush(&mut engine);
        assert!(engine.redo().unwrap());
        flush(&mut engine);
    }
}

#[test]
fn with_matching_surroundings_healing_is_the_clone() {
    let periodic = |x: u32, y: u32| grey(0.4 + 0.2 * noise(x % 32, y % 32));
    for blend_space in layer_core::BlendSpace::ALL {
        let mut pages = Vec::new();
        for preset in [DefaultBrushPreset::CloneStamp, DefaultBrushPreset::HealingBrush] {
            let mut doc = photo(periodic);
            set_blend(&mut doc, blend_space);
            let (mut input, mut engine) = healer(doc, preset, 48., false);
            source_at(&mut engine, 216., 144.);
            stroke(&mut engine, &mut input, 1, [600., 144.], [860., 300.]);
            pages.push(target_pages(engine.backend_mut()));
        }
        assert!(pages[0].iter().any(|(_, page)| page.iter().any(|p| p[3] > 0.)), "{blend_space:?}: the clone painted");
        assert_eq!(pages[0], pages[1], "{blend_space:?}: a membrane of zero leaves the clone exactly");
    }
}

#[test]
fn spot_healing_replaces_a_dot_with_texture_like_its_surroundings() {
    let dot = |x: u32, y: u32| (x as f32 - 520.).hypot(y as f32 - 250.) < 12.;
    let texture = |x: u32, y: u32| if dot(x, y) { 0.05 } else { 0.5 + 0.1 * noise(x, y) };
    for blend_space in layer_core::BlendSpace::ALL {
        let mut doc = photo(|x, y| grey(texture(x, y)));
        set_blend(&mut doc, blend_space);
        let (mut input, mut engine) = healer(doc, DefaultBrushPreset::SpotHealingBrush, 40., false);
        stroke(&mut engine, &mut input, 1, [516., 250.], [524., 250.]);
        let healed = pixels(engine.backend_mut(), TARGET);
        let spot: Vec<_> = (500..540).flat_map(|x| (230..270).map(move |y| (x, y))).filter(|&(x, y)| dot(x, y)).collect();
        let around: Vec<_> = (440..600).flat_map(|x| (170..330).map(move |y| (x, y))).filter(|&(x, y)| (x as f32 - 520.).hypot(y as f32 - 250.) > 40.).collect();
        let inside: Vec<f32> = spot.iter().map(|&(x, y)| healed(x, y)[1]).collect();
        let outside: Vec<f32> = around.iter().map(|&(x, y)| linear(encode(texture(x, y)))).collect();
        assert!(spot.iter().all(|&(x, y)| healed(x, y)[3] > 0.999), "{blend_space:?}");
        assert!((mean(&inside) - mean(&outside)).abs() < 0.01, "{blend_space:?}: mean {} against {}", mean(&inside), mean(&outside));
        let ratio = variance(&inside) / variance(&outside);
        assert!((0.75..1.33).contains(&ratio), "{blend_space:?}: variance ratio {ratio}");
        assert_eq!(counts(&engine).heals, 1);
    }
}

#[test]
fn consecutive_spot_heals_each_remove_their_dot() {
    let dots = [[300., 250.], [700., 250.]];
    let dot = |x: u32, y: u32| dots.iter().any(|d| (x as f32 - d[0]).hypot(y as f32 - d[1]) < 12.);
    let texture = |x: u32, y: u32| if dot(x, y) { 0.05 } else { 0.5 + 0.1 * noise(x, y) };
    for (layer, source) in [(TARGET, RetouchSource::References), (PHOTO, RetouchSource::Editing)] {
        let mut doc = photo(|x, y| grey(texture(x, y)));
        let edit = doc.select_occurrence_edit(doc.target_owner(layer).unwrap()).unwrap();
        doc.apply(edit).unwrap();
        let (mut input, mut engine) = healer(doc, DefaultBrushPreset::SpotHealingBrush, 40., false);
        engine.set_retouch(Some(source));
        flush(&mut engine);
        for (id, [x, y]) in dots.into_iter().enumerate() {
            stroke(&mut engine, &mut input, id as u64 * 20 + 1, [x - 4., y], [x + 4., y]);
        }
        let pixel = pixels(engine.backend_mut(), layer);
        for [cx, cy] in dots {
            let spot: Vec<f32> = (cx as u32 - 20..cx as u32 + 20).flat_map(|x| (cy as u32 - 20..cy as u32 + 20).map(move |y| (x, y)))
                .filter(|&(x, y)| dot(x, y)).map(|(x, y)| pixel(x, y)[1]).collect();
            assert!(mean(&spot) > linear(encode(0.3)), "{source:?}: the dot at {cx} is healed: {}", mean(&spot));
        }
        assert_eq!(counts(&engine).heals, 2, "{source:?}");
    }
}

#[test]
fn retouching_after_reordering_the_references_copies_their_new_order() {
    for preset in [DefaultBrushPreset::HealingBrush, DefaultBrushPreset::CloneStamp] {
        let mut doc = photo(|_, _| [255, 0, 0, 255]);
        add_photo(&mut doc, |_, _| [0, 0, 255, 255]);
        let (mut input, mut engine) = healer(doc, preset, 48., false);
        source_at(&mut engine, 150., 48.);
        stroke(&mut engine, &mut input, 1, [600., 48.], [640., 48.]);
        let before = pixels(engine.backend_mut(), TARGET)(620, 48);
        assert!(close(before, [0., 0., 1., 1.]), "{preset:?}: blue lies on top: {before:?}");
        let root = engine.document().composition().result;
        let mut stack = engine.document().artwork.stacks.get(root).unwrap().clone();
        stack.entries.swap(1, 2);
        let edit = Edit::Stack(RecordChange::replace(&engine.document().artwork.stacks, root, Some(stack)).unwrap());
        engine.apply_edit(edit).unwrap();
        flush(&mut engine);
        stroke(&mut engine, &mut input, 20, [600., 190.], [640., 190.]);
        let after = pixels(engine.backend_mut(), TARGET)(620, 190);
        assert!(close(after, [1., 0., 0., 1.]), "{preset:?}: red lies on top after the reorder: {after:?}");
    }
}

#[test]
fn healing_beside_a_page_edge_takes_the_surroundings_across_it() {
    let healed_beside = |edge: u32| {
        let mut doc = photo_document([1536, 512], move |x, _| grey(if (edge..edge + 64).contains(&x) { 1. } else { 0.1 }));
        doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = layer_core::color::SampleDepth::F32;
        let (mut input, mut engine) = healer(doc, DefaultBrushPreset::HealingBrush, 240., false);
        let x = edge as f32 - 176.;
        source_at(&mut engine, x - 340., 256.);
        stroke(&mut engine, &mut input, 1, [x, 256.], [x, 256.]);
        let healed = pixels(engine.backend_mut(), TARGET);
        (edge - 286..edge - 66).step_by(4).flat_map(|x| [156, 206, 256, 306, 356].map(|y| (x, y))).map(|(x, y)| healed(x, y)).collect::<Vec<_>>()
    };
    let (across, within) = (healed_beside(768), healed_beside(896));
    assert_eq!(across.iter().map(|p| p[3]).collect::<Vec<_>>(), within.iter().map(|p| p[3]).collect::<Vec<_>>(), "both dabs cover the same pixels");
    assert!(within.iter().any(|p| p[3] > 0.999 && p[1] > linear(encode(0.1)) + 0.01), "the bright surroundings lift the heal: {within:?}");
    for (index, (a, b)) in across.iter().zip(&within).enumerate() {
        assert!(close(*a, *b), "pixel {index}: across the page edge {a:?}, within a page {b:?}");
    }
}

#[test]
fn healing_matches_tone_on_the_documents_values() {
    let code = |encoded: f32| (encoded * 255.).round() as u8;
    let texture = |x: u32, y: u32| {
        let c = code(if x < 512 { 0.5 + 0.35 * noise(x, y) } else { 0.4 });
        [c, c, c, 255]
    };
    let destination = f32::from(code(0.4)) / 255.;
    let healed_tone = |blend_space| {
        let mut doc = photo(texture);
        set_blend(&mut doc, blend_space);
        let (mut input, mut engine) = healer(doc, DefaultBrushPreset::HealingBrush, 64., false);
        source_at(&mut engine, 150., 256.);
        stroke(&mut engine, &mut input, 1, [600., 256.], [880., 256.]);
        let healed = pixels(engine.backend_mut(), TARGET);
        let interior: Vec<f32> = (640..840)
            .flat_map(|x| (248..264).map(move |y| (x, y)))
            .map(|(x, y)| layer_core::color::RgbSpace::Srgb.encode(f64::from(healed(x, y)[1])) as f32)
            .collect();
        mean(&interior)
    };
    let perceptual = healed_tone(layer_core::BlendSpace::Perceptual);
    assert!((perceptual - destination).abs() < 0.01, "Perceptual heals to {perceptual}, not {destination}");
    let linear = healed_tone(layer_core::BlendSpace::Linear);
    assert!((linear - destination).abs() > 0.03, "Linear light matches mean light, so its encoded tone {linear} differs");
}

#[test]
fn healing_strokes_from_estimates_paint_the_values_their_ink_accepted() {
    let path = [[580., 190.], [630., 210.], [690., 200.], [750., 240.]];
    for preset in [DefaultBrushPreset::HealingBrush, DefaultBrushPreset::SpotHealingBrush] {
        let mut results = Vec::new();
        for updated in [false, true] {
            let doc = photo(|x, y| grey(texture_and_gradient(x, y)));
            let (mut input, mut engine) = healer(doc, preset, 40., true);
            source_at(&mut engine, 200., 300.);
            estimated_stroke(&mut engine, &mut input, &path, [760., 246.], updated);
            results.push((counts(&engine).heals, target_pages(engine.backend_mut())));
        }
        assert!(results[0].1.iter().any(|(_, page)| page.iter().any(|p| p[3] > 0.)), "{preset:?} painted");
        assert_eq!(results[0].0, results[1].0, "{preset:?}: a late update heals nothing again");
        assert_eq!(results[0].1, results[1].1, "{preset:?}: the stroke paints the values its ink accepted");
    }
}

#[test]
fn each_healing_stroke_is_one_undo_step() {
    for preset in [DefaultBrushPreset::HealingBrush, DefaultBrushPreset::SpotHealingBrush] {
        let doc = photo(|x, y| grey(texture_and_gradient(x, y)));
        let (mut input, mut engine) = healer(doc, preset, 40., false);
        source_at(&mut engine, 200., 300.);
        stroke(&mut engine, &mut input, 1, [600., 200.], [700., 200.]);
        let first = target_pages(engine.backend_mut());
        stroke(&mut engine, &mut input, 20, [600., 300.], [700., 300.]);
        assert_ne!(target_pages(engine.backend_mut()), first);
        assert!(engine.undo().unwrap());
        flush(&mut engine);
        assert_eq!(target_pages(engine.backend_mut()), first, "{preset:?}: one undo removes the second heal");
        assert!(engine.undo().unwrap());
        flush(&mut engine);
        assert!(target_pages(engine.backend_mut()).iter().all(|(_, page)| page.iter().all(|p| p[3] == 0.)), "{preset:?}");
        assert!(!engine.can_undo());
    }
}

#[test]
fn heal_and_spot_heal_live_size_strength_seam_narrow_replay_cancel_undo_redo_and_reopen() {
    use layer_core::StrokeInk;

    let doc = photo(|x, y| {
        if (x as f32 - 512.).hypot(y as f32 - 256.) < 14. {
            grey(0.95)
        } else {
            grey(texture_and_gradient(x, y))
        }
    });

    for preset in [DefaultBrushPreset::HealingBrush, DefaultBrushPreset::SpotHealingBrush] {
        let (mut input, mut engine) = healer(doc.clone(), preset, 24., false);
        let mut brush = engine.configured_brush().clone();
        brush.flow = 0.6;
        brush.stabilization.strength = 0.;
        engine.set_brush(brush.clone()).unwrap();
        if preset == DefaultBrushPreset::HealingBrush {
            source_at(&mut engine, 180., 256.);
        } else {
            engine.set_clone_source(CloneSource::default());
        }
        let down = StrokeInk::from_brush(&brush);
        let wide = StrokeInk { diameter: 96., flow: 1.0, ..down };
        let narrow = StrokeInk { diameter: 24., flow: 0.85, ..down };
        let path: &[([f32; 2], Option<StrokeInk>)] = &[
            ([440., 256.], None),
            ([490., 256.], Some(wide)),
            ([540., 256.], Some(wide)),
            ([600., 256.], Some(narrow)),
            ([620., 256.], Some(narrow)),
        ];
        for (idx, &(pos, ink)) in path.iter().enumerate() {
            let phase = if idx == 0 { PenPhase::Down } else if idx + 1 == path.len() { PenPhase::Up } else { PenPhase::Move };
            let ev = pen(idx as u64 + 1, phase, pos, SampleFlags::PRIMARY);
            input.push(ev).unwrap();
            engine.capture_queued_contact(ev);
            if let Some(i) = ink { engine.queue_ink_change(ev, i); }
            engine.render_frame().unwrap();
        }
        flush(&mut engine);
        assert_eq!(counts(&engine).heals, 1, "{preset:?}: one final heal solve");
        if preset == DefaultBrushPreset::SpotHealingBrush {
            assert_eq!(engine.clone_source(), CloneSource::default(), "Spot Heal needs no origin");
        }
        let live_pages = target_pages(engine.backend_mut());
        let px = pixels(engine.backend_mut(), TARGET);
        assert!(px(512, 224)[3] > 0.5, "{preset:?}: wide middle across seam covers offset row");
        assert_eq!(px(612, 224)[3], 0., "{preset:?}: narrowed lift stays narrow");

        let (mut rin, mut reng) = healer(doc.clone(), preset, 24., false);
        reng.set_brush(brush.clone()).unwrap();
        if preset == DefaultBrushPreset::HealingBrush {
            source_at(&mut reng, 180., 256.);
        } else {
            reng.set_clone_source(CloneSource::default());
        }
        for (idx, &(pos, ink)) in path.iter().enumerate() {
            let phase = if idx == 0 { PenPhase::Down } else if idx + 1 == path.len() { PenPhase::Up } else { PenPhase::Move };
            let ev = pen(idx as u64 + 1, phase, pos, SampleFlags::PRIMARY);
            rin.push(ev).unwrap();
            reng.capture_queued_contact(ev);
            if let Some(i) = ink { reng.queue_ink_change(ev, i); }
        }
        flush(&mut reng);
        assert_eq!(counts(&reng).heals, 1, "{preset:?}: single-frame recorded profile solves once");
        let rec_pages = target_pages(reng.backend_mut());
        assert_eq!(live_pages.len(), rec_pages.len(), "{preset:?}: same solve window pages");
        for ((ca, pa), (cb, pb)) in live_pages.iter().zip(&rec_pages) {
            assert_eq!(ca, cb);
            for (i, (a, b)) in pa.iter().zip(pb).enumerate() {
                for ch in 0..4 {
                    assert!((a[ch] - b[ch]).abs() < 1e-4, "{preset:?} page {ca:?} px {i} ch {ch}: {a:?} vs {b:?}");
                }
            }
        }

        let reopened_doc = Document::from_artwork(engine.document().artwork.clone()).unwrap();
        let (_, mut reopened) = healer(reopened_doc, preset, 24., false);
        assert_eq!(target_pages(reopened.backend_mut()), live_pages, "{preset:?}: reopened output matches");

        assert!(engine.undo().unwrap());
        flush(&mut engine);
        assert!(target_pages(engine.backend_mut()).iter().all(|(_, p)| p.iter().all(|c| c[3] == 0.)), "{preset:?}: one Undo clears healed stroke");
        assert!(engine.redo().unwrap());
        flush(&mut engine);
        assert_eq!(target_pages(engine.backend_mut()), live_pages, "{preset:?}: Redo restores healed output");

        let (mut cin, mut ceng) = healer(doc.clone(), preset, 24., false);
        ceng.set_brush(brush).unwrap();
        if preset == DefaultBrushPreset::HealingBrush {
            source_at(&mut ceng, 180., 256.);
        }
        for (idx, &(pos, ink)) in path.iter().enumerate() {
            let phase = if idx == 0 { PenPhase::Down } else if idx + 1 == path.len() { PenPhase::Cancel } else { PenPhase::Move };
            let ev = pen(idx as u64 + 1, phase, pos, SampleFlags::PRIMARY);
            cin.push(ev).unwrap();
            ceng.capture_queued_contact(ev);
            if let Some(i) = ink { ceng.queue_ink_change(ev, i); }
            ceng.render_frame().unwrap();
        }
        flush(&mut ceng);
        assert_eq!(counts(&ceng).heals, 0, "{preset:?}: Cancel runs no heal solve");
        assert!(!ceng.can_undo(), "{preset:?}: Cancel leaves history empty");
        assert!(target_pages(ceng.backend_mut()).iter().all(|(_, p)| p.iter().all(|c| c[3] == 0.)), "{preset:?}: Cancel leaves target untouched");
    }
}
