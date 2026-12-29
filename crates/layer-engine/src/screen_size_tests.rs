const SCREEN_FRAME_NS: u64 = 16_000_000;

fn on_screen(mut brush: BrushSnapshot, on: bool) -> BrushSnapshot {
    Arc::make_mut(brush.options.get_or_insert_default()).screen_size = on;
    brush
}

fn zoom_to(engine: &mut CanvasEngine<RecordingRenderer>, zoom: f32, revision: u64) {
    engine.set_view(
        ViewState { document_to_surface: [zoom, 0., 0., zoom, 0., 0.], ..view(8192, 4096) },
        ViewTransform { revision, surface_to_document: [1. / zoom, 0., 0., 1. / zoom, 0., 0.] },
    );
}

fn screen_engine(brush: BrushSnapshot, zoom: f32, density: f32) -> (InputProducer<PenEvent>, CanvasEngine<RecordingRenderer>) {
    let (input, mut engine) = engine("Size on screen", 8192, 4096);
    engine.set_display_scale(density);
    zoom_to(&mut engine, zoom, 2);
    engine.set_brush(brush).unwrap();
    (input, engine)
}

fn screen_pen(index: u64, revision: u64) -> PenEvent {
    let phase = match index { 0 => PenPhase::Down, 5 => PenPhase::Up, _ => PenPhase::Move };
    PenEvent {
        timestamp_ns: 1_000_000_000 + index * SCREEN_FRAME_NS,
        view_revision: revision,
        surface_position: Point { x: 200. + index.min(4) as f32 * 60., y: 300. },
        pressure: if phase == PenPhase::Up { 0. } else { 1. },
        ..event(index + 1, phase, 0.)
    }
}

fn draw_screen_pen(input: &mut InputProducer<PenEvent>, engine: &mut CanvasEngine<RecordingRenderer>, pens: std::ops::Range<u64>, revision: u64) {
    for index in pens {
        input.push(screen_pen(index, revision)).unwrap();
        engine.render_frame_at(1_000_000_000 + index * SCREEN_FRAME_NS).unwrap();
    }
}

fn finish_screen_pen(engine: &mut CanvasEngine<RecordingRenderer>) {
    for frame in 6..14 { engine.render_frame_at(1_000_000_000 + frame * SCREEN_FRAME_NS).unwrap(); }
    assert!(!engine.has_active_stroke());
}

fn height_of(dabs: &[Dab]) -> f32 {
    let (top, bottom) = dabs.iter().fold((f32::MAX, f32::MIN), |(top, bottom), dab| {
        let reach = (dab.radii[0] * dab.rotation[1]).hypot(dab.radii[1] * dab.rotation[0]);
        (top.min(dab.center.y - reach), bottom.max(dab.center.y + reach))
    });
    bottom - top
}

fn outline_height(engine: &CanvasEngine<RecordingRenderer>, revision: u64) -> f32 {
    height_of(&engine.cursor_contacts(PenEvent { phase: PenPhase::Hover, ..screen_pen(0, revision) }, &mut DabGenerator::default(), 0))
}

fn screen_brushes() -> Vec<(&'static str, BrushSnapshot)> {
    use layer_core::DefaultBrushPreset as Preset;
    let sized = |preset| BrushSnapshot { diameter: 40., ..default_brush(preset) };
    let ordered = |mut brush: BrushSnapshot| {
        brush.stabilization.filter = layer_core::InputFilter::Ordered;
        brush.stabilization.strength = 0.;
        brush
    };
    let stamp = || BrushSnapshot { diameter: 40., ..Default::default() };
    vec![
        ("G-Pen", sized(Preset::GPen)),
        ("Eraser", sized(Preset::Eraser)),
        ("Paintbrush", sized(Preset::Paintbrush)),
        ("Stamp", stamp()),
        ("Imported Procreate", ordered(stamp())),
        ("Second tip 0.5 + 12 px", BrushSnapshot {
            second_brush: Some(layer_core::BrushSecond { size_offset: 12., ..second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 0.5, 0.5, 1) }), ..stamp() }),
        ("Second tip 1 + 30 px", BrushSnapshot {
            second_brush: Some(layer_core::BrushSecond { size_offset: 30., ..second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 1., 0.5, 1) }), ..stamp() }),
        ("Pencil", sized(Preset::Pencil)),
        ("Chalk", sized(Preset::Chalk)),
        ("Airbrush", sized(Preset::Airbrush)),
        ("Soft Blender", sized(Preset::SoftBlender)),
        ("Smudge", sized(Preset::Smudge)),
        ("Healing Brush", sized(Preset::HealingBrush)),
    ]
}

#[test]
fn a_brush_sized_on_screen_paints_and_outlines_the_same_width_at_every_zoom() {
    let near = |a: f32, b: f32| (a - b).abs() <= 0.01 * b;
    for (name, brush) in screen_brushes() {
        let stroke = |on, zoom, density| {
            let (mut input, mut engine) = screen_engine(on_screen(brush.clone(), on), zoom, density);
            let outline = outline_height(&engine, 2);
            draw_screen_pen(&mut input, &mut engine, 0..6, 2);
            finish_screen_pen(&mut engine);
            let (second, first): (Vec<_>, Vec<_>) = engine.backend().persistent.iter().partition(|dab| dab.is_second_tip());
            assert!(!first.is_empty() && second.is_empty() == brush.second_brush.is_none(), "{name}");
            [height_of(&first), outline, if second.is_empty() { 0. } else { height_of(&second) }].map(|size| size * zoom)
        };
        let [painted, outline, second] = stroke(false, 1., 1.);
        assert!(near(outline, painted), "{name}: outline {outline}, painted {painted}");
        for (zoom, density) in [0.25, 1., 4.].into_iter().flat_map(|zoom| [(zoom, 1.), (zoom, 2.)]) {
            for (on, scale) in [(true, 1.), (false, zoom)] {
                let measured = stroke(on, zoom, density);
                let expected = [painted, outline, second].map(|size| size * scale);
                assert!(measured.iter().zip(expected).all(|(&size, expected)| near(size, expected) || size == expected),
                    "{name}, on {on}, zoom {zoom}, density {density}: {measured:?} instead of {expected:?}");
            }
        }
    }
}

#[test]
fn a_stroke_keeps_the_screen_size_of_its_pen_down() {
    let brush = on_screen(BrushSnapshot { diameter: 40., ..Default::default() }, true);
    let widths = |engine: &CanvasEngine<RecordingRenderer>| {
        let widths: Vec<_> = engine.backend().persistent.iter().map(|dab| dab.radii[0] * 2.).collect();
        assert!(widths.len() > 4);
        widths
    };

    let (mut input, mut engine) = screen_engine(brush.clone(), 4., 1.);
    draw_screen_pen(&mut input, &mut engine, 0..3, 2);
    zoom_to(&mut engine, 0.5, 3);
    draw_screen_pen(&mut input, &mut engine, 3..6, 3);
    finish_screen_pen(&mut engine);
    assert!(widths(&engine).iter().all(|width| (width - 10.).abs() < 0.01));
    assert!((outline_height(&engine, 3) - 80.).abs() < 0.01, "the next stroke follows the new zoom");

    let (mut input, mut engine) = screen_engine(brush, 4., 1.);
    for index in 0..6 { input.push(screen_pen(index, 2)).unwrap(); }
    zoom_to(&mut engine, 0.5, 3);
    finish_screen_pen(&mut engine);
    assert!(widths(&engine).iter().all(|width| (width - 10.).abs() < 0.01), "a waiting stroke keeps the zoom it was drawn at");
}

#[test]
fn a_brush_sized_on_screen_stops_at_ten_thousand_pixels_with_one_factor_for_both_tips() {
    let brush = |second| on_screen(BrushSnapshot { diameter: 200., second_brush: second, ..Default::default() }, true);
    let wide = layer_core::BrushSecond { size_offset: 200., ..second_brush_test(layer_core::SecondBrushJoin::Multiply, 1., 1., 0.5, 1) };
    for (second, width, second_width) in [(None, 10_000., None), (Some(wide), 5_000., Some(10_000.))] {
        let (mut input, mut engine) = screen_engine(brush(second), 0.01, 1.);
        assert!((outline_height(&engine, 2) - width).abs() < 1.);
        draw_screen_pen(&mut input, &mut engine, 0..1, 2);
        let sized = &engine.active_stroke.as_ref().unwrap().brush;
        assert!((sized.diameter - width).abs() < 1.);
        let second_size = sized.active_second_brush().map(|second| second.resolved_diameter(sized.diameter));
        assert_eq!(second_size.map(f32::round), second_width);
    }
}

#[test]
fn editing_the_last_stroke_keeps_its_screen_size_and_the_brush_that_was_chosen() {
    let chosen = on_screen(BrushSnapshot { diameter: 40., ..Default::default() }, true);
    let (mut input, mut engine) = screen_engine(chosen.clone(), 4., 1.);
    engine.set_live_contact(Some(crate::LiveContactMetadata { preset_id: 1, contact_generation: 1, primary_color_linear: chosen.color_rgba_linear }));
    for index in 0..6 {
        let pen = screen_pen(index, 2);
        input.push(pen).unwrap();
        engine.capture_queued_contact(pen);
    }
    render_live_frame(&mut engine, 1_100_000_000);
    render_live_frame(&mut engine, 1_200_000_000);
    engine.poll_stamp_publication().unwrap();
    assert!(engine.backend().persistent.iter().all(|dab| (dab.radii[0] - 5.).abs() < 0.01));
    assert_eq!(engine.live_edit_accepted_brush().unwrap().diameter, 40.);

    zoom_to(&mut engine, 1., 3);
    engine.backend_mut().persistent.clear();
    let bigger = BrushSnapshot { diameter: 80., ..engine.live_edit_accepted_brush().unwrap().clone() };
    assert_eq!(engine.settle_last_stroke(crate::LiveBrushEdit::replace(bigger)), crate::LiveEditSubmitResult::Accepted);
    for frame in 0..4 { render_live_frame(&mut engine, 1_300_000_000 + frame * SCREEN_FRAME_NS); }
    engine.poll_stamp_publication().unwrap();
    let redrawn = &engine.backend().persistent;
    assert!(!redrawn.is_empty() && redrawn.iter().all(|dab| (dab.radii[0] - 10.).abs() < 0.01), "{:?}", redrawn.first());
    assert_eq!(engine.live_edit_accepted_brush().unwrap().diameter, 80.);
}
