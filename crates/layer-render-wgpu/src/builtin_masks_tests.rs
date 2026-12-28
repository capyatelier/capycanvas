use super::*;

#[test]
fn generated_pixels_do_not_signal_readiness_before_upload() {
    let compiler = crate::compile::tests::scope(1);
    let pixels = Deferred::new(|| {
        std::sync::Mutex::new(Some(Ok(PreparedMask {
            width: 1,
            height: 1,
            pixels: vec![255].into(),
            outline: None,
        })))
    });
    crate::compile::execute(||pixels.compile());
    let mut masks = Masks { pictures: brush_pictures(), masks: vec![Mask {
        id: AssetId::from("test:tip"),
        pixels: Pixels::Here(pixels),
        requested: true,
        selected: true,
        uploaded: false,
    }] };
    assert!(!masks.ready());
    assert_eq!(masks.take_ready(&compiler).unwrap().len(), 1);
    assert!(masks.ready());
    assert!(masks.take_ready(&compiler).unwrap().is_empty());
}

#[test]
fn brush_tips_are_generated_while_an_unrelated_pipeline_is_still_compiling() {
    let compiler = crate::compile::tests::scope(2);
    let (entered, started) = std::sync::mpsc::channel();
    let (release, held) = std::sync::mpsc::channel::<()>();
    let pipeline = Deferred::pipeline(move |_| {
        entered.send(()).unwrap();
        let _ = held.recv();
        Compilation::Ready(())
    });
    compiler.require([&pipeline], startup::BRUSH);
    started.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    let style = layer_render::DabStyle::for_brush(
        &layer_core::default_brush(layer_core::DefaultBrushPreset::GouacheFlat), layer_core::StrokeTool::Brush);
    let mut masks = Masks::default();
    masks.style(&compiler, &style, startup::BRUSH, None);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    let mut generated = Vec::new();
    while !masks.idle() {
        generated.extend(masks.take_ready(&compiler).unwrap().into_iter().map(|(id, _)| id));
        assert!(std::time::Instant::now() < deadline, "Gouache's tip waited for a compile it does not use");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(!generated.is_empty());
    assert!(!pipeline.ready());
    release.send(()).unwrap();
}

fn late_pictures() -> &'static BrushPictures {
    Box::leak(Box::new(BrushPictures::new(|asset| layer_core::tip_masks::picture_files().any(|id| id == asset))))
}

fn deliver(pictures: &BrushPictures) -> usize {
    std::iter::from_fn(|| pictures.next())
        .map(|asset| pictures.arrived(asset, Some(layer_core::tip_masks::builtin_picture_png(asset).unwrap().into_owned().into())))
        .count()
}

#[test]
fn a_late_picture_takes_no_compile_slot_and_holds_only_the_brush_that_was_selected() {
    let compiler = crate::compile::tests::scope(2);
    let pictures = late_pictures();
    let style = |preset| layer_render::DabStyle::for_brush(&layer_core::default_brush(preset), layer_core::StrokeTool::Brush);
    let mut masks = Masks::new(pictures);
    let mut embedded = Masks::new(brush_pictures());
    masks.style(&compiler, &style(layer_core::DefaultBrushPreset::GouacheFlat), startup::STARTUP_BRUSH, Some(1));
    assert_eq!(compiler.pending(), 0);
    assert!(!masks.ready() && !masks.idle());
    let settle = |masks: &mut Masks| crate::test_support::wait_until("decoded pictures", || {
        let ready = masks.take_ready(&compiler).unwrap();
        if ready.is_empty() { Err(()) } else { Ok(ready) }
    });
    assert!(deliver(pictures) > 0);
    let mut late = settle(&mut masks);
    while !masks.ready() { late.extend(settle(&mut masks)); }
    embedded.style(&compiler, &style(layer_core::DefaultBrushPreset::GouacheFlat), startup::BRUSH, None);
    let mut early = settle(&mut embedded);
    while !embedded.idle() { early.extend(settle(&mut embedded)); }
    late.sort_by(|a, b| a.0.cmp(&b.0));
    early.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(late.len(), early.len());
    for ((id, late), (expected, early)) in late.iter().zip(&early) {
        assert_eq!((id, late.width, late.height, &late.pixels), (expected, early.width, early.height, &early.pixels));
        assert_eq!(late.outline, early.outline);
    }
    let mut other = style(layer_core::DefaultBrushPreset::GouacheFlat);
    other.grain.as_mut().unwrap().texture = Some(AssetId::from(layer_core::tip_masks::BRIGHTLING_STROKE_TEXTURE));
    masks.style(&compiler, &other, startup::BRUSH, None);
    assert!(pictures.waits() && masks.ready() && !masks.idle(), "a preview of another brush leaves the selected brush ready");
}

#[test]
fn a_stroke_waits_for_a_late_picture_and_then_paints_as_if_it_had_been_there() {
    let color = Default::default();
    let reference = WgpuRasterizer::new_native_headless(color).unwrap();
    let doc = layer_core::Document::new(layer_core::authored::PortableId::random(), 128, 128, layer_core::DocumentNames { paint: "Ink".into(), paper: "Paper".into() });
    let brush = layer_core::BrushSnapshot { second_brush: None, ..layer_core::default_brush(layer_core::DefaultBrushPreset::GouacheFlat) };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    let paint = |mut r: WgpuRasterizer, ready: fn(StartupProgress) -> bool| {
        r.prepare_startup(&doc, &brush, false).unwrap();
        crate::test_support::wait_startup(&mut r, deadline, ready, format_args!("before the stroke"));
        let (mut producer, consumer) = layer_engine::input_queue(16);
        let mut engine = layer_engine::CanvasEngine::new(r, doc.clone(), consumer, crate::test_support::view([128, 128]), layer_engine::ViewTransform::IDENTITY).unwrap();
        engine.set_brush(brush.clone());
        for (at, (x, phase)) in [(24., layer_engine::PenPhase::Down), (88., layer_engine::PenPhase::Move), (96., layer_engine::PenPhase::Up)].into_iter().enumerate() {
            producer.push(crate::test_support::pen(at as u64 + 1, phase, [x, 64.], layer_engine::SampleFlags::PRIMARY)).unwrap();
        }
        engine
    };
    let mut early = paint(crate::test_support::staged_renderer(&reference, color), |progress| progress.complete);
    let pictures = late_pictures();
    let mut staged = crate::test_support::staged_renderer(&reference, color);
    staged.startup.as_mut().unwrap().masks = Masks::new(pictures);
    let (wake, woken) = std::sync::mpsc::channel();
    staged.set_preparation_wake(Arc::new(move || { let _ = wake.send(()); }));
    let mut late = paint(staged, |progress| progress.canvas_ready && !progress.brush_ready);
    let frame = |engine: &mut layer_engine::CanvasEngine<WgpuRasterizer>| {
        engine.backend_mut().poll_startup().unwrap();
        engine.render_frame().unwrap();
        engine.backend().held_frame.clone()
    };
    let mut reach_picture = || crate::test_support::wait_until("the stroke reaches its picture", || {
        match frame(&mut late) {
            Some(frame_demand::UnitWait::Input(frame_demand::Producer::Texture(..), _)) => Ok(()),
            held => Err(format!("{held:?}")),
        }
    });
    reach_picture();
    pictures.arrived(pictures.next().unwrap(), None);
    reach_picture();
    assert!(pictures.waits());
    while woken.try_recv().is_ok() {}
    assert!(deliver(pictures) > 0);
    woken.recv_timeout(std::time::Duration::from_secs(5)).expect("the picture wakes the painter");
    crate::test_support::wait_startup(late.backend_mut(), deadline, |progress| progress.complete, format_args!("after the picture"));
    for engine in [&mut early, &mut late] {
        crate::test_support::wait_until("the stroke is painted", || match frame(engine) {
            None if !engine.has_pending_input() && !engine.has_pending_document_edits() => Ok(()),
            held => Err(format!("{held:?}")),
        });
    }
    crate::test_support::assert_same_canonical(late.backend_mut(), early.backend_mut());
    drop((early, late, reference));
    finish_shader_compiler_shutdown();
}
