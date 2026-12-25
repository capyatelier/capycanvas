//! Merges bake their members into one layer: for Normal stacks the merged
//! composite equals the one before, in both blend spaces, and one undo step
//! restores the layers.
mod support;
use layer_core::*;
use layer_engine::{InputProducer, PenEvent};
use support::*;

/// Merged pixels are recomposited in another order than the display's, so
/// 8-bit captures may round one code apart.
const TOLERANCE: u8 = 1;
const TRANSLUCENT_MERGE_OVER_PAPER_TOLERANCE: u8 = TOLERANCE + 1;

fn merge(engine: &mut Engine, kind: MergeKind) -> OccurrenceHandle {
    let plan = engine.document().merge_plan(kind).unwrap();
    let result = plan.result;
    engine.insert_with_operations(plan.edits, vec![(plan.target, plan.operation)], None).unwrap();
    result
}

fn operate(engine: &mut Engine, id: OccurrenceHandle, kind: RasterOperationKind) {
    let target = engine.document().scene().source_target(id).unwrap();
    let coverage = engine.document().artwork.coverage.next_handle();
    let domain = engine.document().target_extent(target);
    engine
        .append_raster_operation(target, RasterOperation {
            placement: Affine::IDENTITY,
            coverage: CoverageSnapshot::reveal_all(coverage, domain, [0, 0]),
            kind,
        })
        .unwrap();
    submit_raster_backing(engine);
}

fn gradient(engine: &mut Engine, name: &str, colors: [[f32; 4]; 2], vertical: bool) {
    let id = self::id(engine, name);
    let end = if vertical { Point { x: 0., y: SIZE[1] as f32 } } else { Point { x: SIZE[0] as f32, y: 0. } };
    operate(engine, id, RasterOperationKind::Gradient { texture: Default::default(), start: Point::default(), end, gradient:layer_core::GradientDefinition {stops:colors.into_iter().enumerate().map(|(i,rgba)|layer_core::GradientStop {position:i as f32,color:layer_core::color::RgbColor::from_linear(layer_core::color::RgbSpace::Srgb,rgba).unwrap()}).collect(),interpolation:layer_core::ColorMixSpace::LinearRgb},shape:layer_core::GradientShape::Linear,reverse:false,opacity:1.,alpha_locked:false });
}

fn document(names: &[&str], space: BlendSpace) -> Document { named_document(names, SIZE, space) }

fn id(engine: &Engine, name: &str) -> OccurrenceHandle { named_occurrence(engine.document(), name) }

fn edit(engine: &mut Engine, name: &str, change: impl FnOnce(&mut Occurrence)) {
    let edit = occurrence_edit(engine.document(), id(engine, name), change);
    engine.apply_edit(edit).unwrap();
}

fn stroke(engine: &mut Engine, input: &mut InputProducer<PenEvent>, name: &str, color: [f32; 4], from: Point, to: Point, start: u64) {
    engine.set_active_layer(id(engine, name)).unwrap();
    draw(engine, input, color, from, to, start);
}

/// Top to bottom: a stroke masked by a polygon at 60% opacity, a stroke over
/// a gradient, then the paper.
fn painted(space: BlendSpace) -> (Engine, InputProducer<PenEvent>) {
    let (mut engine, mut input) = engine(document(&["Upper", "Lower"], space));
    gradient(&mut engine, "Lower", [[0.9, 0.3, 0.1, 1.], [0.1, 0.6, 0.8, 0.4]], false);
    stroke(&mut engine, &mut input, "Lower", [0.1, 0.1, 0.8, 1.], Point { x: 20., y: 200. }, Point { x: 360., y: 40. }, 1_000_000_000);
    stroke(&mut engine, &mut input, "Upper", [0.9, 0.8, 0.1, 0.9], Point { x: 30., y: 30. }, Point { x: 350., y: 220. }, 2_000_000_000);
    let upper = id(&engine, "Upper");
    engine.apply_edit(occurrence_edit(engine.document(), upper, |o| o.opacity = 0.6)).unwrap();
    add_selection_mask(&mut engine, upper, Selection::polygon(vec![
        Point { x: 0., y: 0. },
        Point { x: 300., y: 20. },
        Point { x: 250., y: 256. },
    ]).unwrap(), 0.);
    (engine, input)
}

/// Over a transparent backdrop: a translucent merge stored in 8 bits and
/// composited over opaque paper can round one code further.
#[test]
fn merge_down_keeps_the_composite_in_one_undo_step() {
    for space in BlendSpace::ALL {
        merge_down_in(space);
    }
}
fn merge_down_in(space: BlendSpace) {
    let (mut engine, _input) = painted(space);
    edit(&mut engine, "Paper", |o| o.visible = false);
    let original = image(&mut engine, 3_000_000_000);
    let result = merge(&mut engine, MergeKind::Down);
    let merged = image(&mut engine, 4_000_000_000);
    merged.assert_near(&original, TOLERANCE, "merged");
    let scene = engine.document().scene();
    assert_eq!(scene.order().len(), 2, "the result replaces both layers");
    let merged_use = scene.occurrence(result).unwrap();
    assert!(scene.order()[0] == result && merged_use.mask.is_none() && merged_use.opacity == 1.);
    let archive = package_bytes(engine.document());
    let (mut reopened, _) = support::engine(reopen(&archive));
    image(&mut reopened, 0).assert_near(&original, TOLERANCE, "saved and reopened");
    assert!(engine.undo().unwrap());
    image(&mut engine, 4_100_000_000).assert_eq(&original, "one undo step restores the layers");
    assert_eq!(engine.document().scene().order().len(), 3);
    assert!(engine.redo().unwrap());
    image(&mut engine, 4_200_000_000).assert_near(&original, TOLERANCE, "redo");
}

#[test]
fn a_merge_right_after_a_stroke_bakes_it_and_undo_restores_it() {
    let (mut engine, mut input) = engine(document(&["Upper", "Lower"], BlendSpace::Linear));
    stroke(&mut engine, &mut input, "Lower", [0.2, 0.7, 0.3, 1.], Point { x: 20., y: 40. }, Point { x: 360., y: 200. }, 1_000_000_000);
    let original = image(&mut engine, 1_500_000_000);
    stroke(&mut engine, &mut input, "Upper", [0.9, 0.1, 0.4, 0.8], Point { x: 30., y: 220. }, Point { x: 340., y: 30. }, 2_000_000_000);
    merge(&mut engine, MergeKind::Down);
    let merged = image(&mut engine, 3_000_000_000);
    assert!(engine.undo().unwrap());
    let restored = image(&mut engine, 3_100_000_000);
    merged.assert_near(&restored, TOLERANCE, "the merge keeps the stroke it followed");
    assert!(engine.undo().unwrap());
    image(&mut engine, 3_200_000_000).assert_eq(&original, "undoing the stroke too");
}

#[test]
fn clipping_stacks_and_groups_merge_to_the_same_composite() {
    for space in BlendSpace::ALL {
        clipping_stacks_and_groups_in(space);
    }
}
fn clipping_stacks_and_groups_in(space: BlendSpace) {
    let (mut engine, mut input) = engine(document(&["Group", "Front", "Back", "Shade", "Base"], space));
    let group = id(&engine, "Group");
    let children = [id(&engine, "Front"), id(&engine, "Back")];
    let edit_group = convert_group(engine.document(), group, &children);
    engine.apply_edit(edit_group).unwrap();
    edit(&mut engine, "Group", |o| o.opacity = 0.7);
    edit(&mut engine, "Shade", |layer| {
        layer.attachment = layer_core::Attachment::Clip;
        layer.blend = LayerBlend::Multiply;
    });
    gradient(&mut engine, "Base", [[0.8, 0.7, 0.2, 1.], [0.3, 0.2, 0.9, 0.7]], true);
    stroke(&mut engine, &mut input, "Shade", [0.2, 0.5, 0.9, 1.], Point { x: 10., y: 128. }, Point { x: 370., y: 128. }, 1_000_000_000);
    stroke(&mut engine, &mut input, "Back", [0.9, 0.1, 0.1, 1.], Point { x: 60., y: 20. }, Point { x: 60., y: 240. }, 2_000_000_000);
    stroke(&mut engine, &mut input, "Front", [0.1, 0.9, 0.2, 0.8], Point { x: 20., y: 60. }, Point { x: 300., y: 60. }, 3_000_000_000);
    let original = image(&mut engine, 4_000_000_000);
    engine.set_active_layer(id(&engine, "Base")).unwrap();
    assert_eq!(engine.document().merge_down(), MergeDown::ClippingStack);
    merge(&mut engine, MergeKind::Down);
    image(&mut engine, 5_000_000_000).assert_near(&original, TOLERANCE, "clipping stack");
    engine.set_active_layer(group).unwrap();
    merge(&mut engine, MergeKind::Group);
    image(&mut engine, 6_000_000_000).assert_near(&original, TOLERANCE, "group");
    assert_eq!(engine.document().scene().order().len(), 3);
    assert!(engine.undo().unwrap());
    assert!(engine.undo().unwrap());
    image(&mut engine, 6_100_000_000).assert_eq(&original, "undo both merges");
}

#[test]
fn merge_visible_and_flatten_keep_the_composite() {
    for space in BlendSpace::ALL {
        merge_visible_and_flatten_in(space);
    }
}
fn merge_visible_and_flatten_in(space: BlendSpace) {
    let (mut engine, mut input) = painted(space);
    let mut candidate = engine.document().clone();
    let hidden = add_paint(&mut candidate, "Hidden", 1);
    let root = candidate.composition().result;
    let OccurrenceContent::Paint(source) = candidate.scene().occurrence(hidden).unwrap().content else { unreachable!() };
    let paint_change = RecordChange::insert(&engine.document().artwork.paint, candidate.artwork.paint.get(source).unwrap().clone());
    let occurrence_change = RecordChange::insert(&engine.document().artwork.occurrences, candidate.scene().occurrence(hidden).unwrap().clone());
    let stack_change = RecordChange::replace(&engine.document().artwork.stacks, root, Some(candidate.artwork.stacks.get(root).unwrap().clone())).unwrap();
    engine.apply_edit(Edit::Batch(vec![Edit::Paint(paint_change), Edit::Occurrence(occurrence_change), Edit::Stack(stack_change)])).unwrap();
    stroke(&mut engine, &mut input, "Hidden", [0., 0., 0., 1.], Point { x: 0., y: 0. }, Point { x: 380., y: 250. }, 3_000_000_000);
    edit(&mut engine, "Hidden", |o| o.visible = false);
    let original = image(&mut engine, 4_000_000_000);
    let paper = id(&engine, "Paper");
    let paper_occurrence = engine.document().scene().occurrence(paper).unwrap().clone();
    let paper_application = engine.document().scene().effect_application(paper).unwrap().clone();
    assert!(layer_core::paper::is_paper(&paper_application.program));
    let assert_paper = |engine: &Engine| {
        assert_eq!(engine.document().scene().occurrence(paper), Some(&paper_occurrence));
        assert_eq!(engine.document().scene().effect_application(paper), Some(&paper_application));
    };
    merge(&mut engine, MergeKind::Visible);
    image(&mut engine, 5_000_000_000).assert_near(&original, TRANSLUCENT_MERGE_OVER_PAPER_TOLERANCE, "merge visible");
    assert!(engine.document().scene().occurrence(hidden).is_some(), "hidden layers stay");
    assert_paper(&engine);
    assert!(engine.undo().unwrap());
    let flattened = merge(&mut engine, MergeKind::Flatten);
    let flattened_image = image(&mut engine, 6_000_000_000);
    flattened_image.assert_near(&original, TRANSLUCENT_MERGE_OVER_PAPER_TOLERANCE, "flatten");
    assert_eq!(engine.document().scene().order(), &[flattened, paper]);
    assert!(engine.document().scene().paint_source(flattened).is_some());
    assert!(engine.document().scene().occurrence(hidden).is_none());
    assert_paper(&engine);
    assert!(engine.undo().unwrap());
    image(&mut engine, 6_100_000_000).assert_eq(&original, "undo");
    assert_paper(&engine);
    assert!(engine.redo().unwrap());
    image(&mut engine, 6_200_000_000).assert_eq(&flattened_image, "redo flatten");
    assert_eq!(engine.document().scene().order(), &[flattened, paper]);
    assert_paper(&engine);
}

#[test]
fn stamp_visible_adds_the_composite_of_every_visible_layer() {
    for space in BlendSpace::ALL {
        stamp_visible_in(space);
    }
}
fn stamp_visible_in(space: BlendSpace) {
    let (mut engine, _input) = painted(space);
    let original = image(&mut engine, 3_000_000_000);
    let stamp = merge(&mut engine, MergeKind::Stamp);
    image(&mut engine, 4_000_000_000);
    assert_eq!(engine.document().scene().order()[0], stamp);
    for name in ["Upper", "Lower"] {
        edit(&mut engine, name, |o| o.visible = false);
    }
    image(&mut engine, 5_000_000_000).assert_near(&original, TOLERANCE, "the stamp alone");
}

#[test]
fn an_effect_applies_to_the_layer_below() {
    for space in BlendSpace::ALL {
        for filter in ["black_white", "gaussian_blur"] {
            let (mut engine, mut input) = engine(document(&["Effect", "Photo", "Backdrop"], space));
            gradient(&mut engine, "Photo", [[0.9, 0.3, 0.1, 1.], [0.1, 0.6, 0.8, 1.]], false);
            gradient(&mut engine, "Backdrop", [[0.2, 0.2, 0.2, 1.], [0.8, 0.8, 0.8, 1.]], true);
            stroke(&mut engine, &mut input, "Photo", [0.05, 0.05, 0.05, 1.], Point { x: 40., y: 128. }, Point { x: 340., y: 128. }, 500_000_000);
            let definition = bundled_effect_catalog().get(filter).unwrap();
            let apply = effect_edit(engine.document(), id(&engine, "Effect"), EffectInstance::new(definition.program()));
            engine.apply_edit(apply).unwrap();
            let original = image(&mut engine, 1_000_000_000);
            let fill = id(&engine, "Paper");
            let fill_application = engine.document().scene().effect_application(fill).unwrap().clone();
            let fill_program = fill_application.program.clone();
            engine.set_active_layer(id(&engine, "Effect")).unwrap();
            assert_eq!(engine.document().merge_down(), MergeDown::ApplyEffect);
            merge(&mut engine, MergeKind::Down);
            image(&mut engine, 2_000_000_000).assert_near(&original, TOLERANCE, &format!("{space:?} {filter} over an opaque layer"));
            let scene = engine.document().scene();
            assert!(scene.order().iter().all(|h| *h == fill || scene.effect(*h).is_none()));
            assert_eq!(scene.effect_application(fill), Some(&fill_application));
            assert_eq!(engine.document().scene().effect_application(fill).unwrap().program, fill_program);
        }
    }
}

#[test]
fn pixels_outside_the_canvas_survive_a_merge() {
    let (mut engine, _input) = painted(BlendSpace::Linear);
    edit(&mut engine, "Upper", |layer| {
        layer.offset = [-120, 40];
        layer.mask = None;
    });
    let grow = CanvasGeometry::crop(CanvasRect { origin: [-200, -64], size: [SIZE[0] + 400, SIZE[1] + 128] });
    engine.apply_canvas_geometry(&grow).unwrap();
    let revealed = image(&mut engine, 3_000_000_000);
    assert!(engine.undo().unwrap());
    merge(&mut engine, MergeKind::Down);
    image(&mut engine, 4_000_000_000);
    engine.apply_canvas_geometry(&grow).unwrap();
    image(&mut engine, 5_000_000_000).assert_near(&revealed, TOLERANCE, "hidden pixels of both layers");
}

#[test]
fn placed_photos_and_watercolor_become_plain_pixels() {
    for space in BlendSpace::ALL {
        placed_photos_and_watercolor_in(space);
    }
}
fn placed_photos_and_watercolor_in(space: BlendSpace) {
    let mut doc = document(&["Wash", "Photo"], space);
    let photo = named_occurrence(&doc, "Photo");
    paint_mut(&mut doc, photo).base = Some(layer_core::authored::PaintBase::new((color::source::rgba8_source([300, 200], |x, y| {
        [(x * 5 % 256) as u8, (y * 3 % 256) as u8, ((x ^ y) % 256) as u8, 255]
    })).into()));
    paint_mut(&mut doc, photo).domain = [300, 200];
    doc.artwork.occurrences.get_mut(photo).unwrap().offset = [40, 10];
    let wash = named_occurrence(&doc, "Wash");
    let data = wet_fixture::wet_raster(doc.composition().color, raster::RasterWatercolor { wet_edge: 0.56, burnt_edge: 0.12, edge_width: 8. },
        [[0, 0], [1, 0]], [26, 77, 230, 255], 200, |x, y| (40..330).contains(&x) && (60..190).contains(&y));
    paint_mut(&mut doc, wash).raster = raster::RasterRevision::backed(data);
    let (mut engine, _input) = engine(doc);
    engine.set_active_layer(id(&engine, "Wash")).unwrap();
    let original = image(&mut engine, 2_000_000_000);
    let result = merge(&mut engine, MergeKind::Down);
    image(&mut engine, 3_000_000_000).assert_near(&original, TOLERANCE, "merged photo and wash");
    let source = paint(engine.document(), result);
    assert!(source.base.is_none());
    let data = source.raster.wait_data().unwrap();
    assert!(data.watercolor.is_none() && data.tiles.keys().all(|k| k.plane == raster::RasterPlane::Color), "no wet state remains");
}

/// Blurs spread coverage, so their bakes can round alpha past one. Every
/// result must still save and reopen as it looked, in both blend spaces at
/// 8 and 16 bits.
#[test]
fn bakes_of_blurs_save_and_reopen() {
    for depth in [color::SampleDepth::U8, color::SampleDepth::U16] {
        for space in BlendSpace::ALL {
            let mut doc = document(&["Blur", "Photo"], space);
            doc.artwork.compositions.get_mut(doc.artwork.root).unwrap().color.depth = depth;
            let photo = named_occurrence(&doc, "Photo");
            paint_mut(&mut doc, photo).base = Some(layer_core::authored::PaintBase::new((color::source::rgba8_source(SIZE, |x, y| {
                let inside = (60..320).contains(&x) && (40..210).contains(&y);
                [(x * 3 % 256) as u8, (y * 5 % 256) as u8, 200, if inside { 255 } else if (x + y) % 7 == 0 { 90 } else { 0 }]
            })).into()));
            let mut blur = EffectInstance::new(bundled_effect_catalog().get(SeparationFilters::BLUR).unwrap().program());
            blur.set("sigma", EffectValue::Number(6.)).unwrap();
            let edit = effect_edit(&doc, named_occurrence(&doc, "Blur"), blur);
            doc.apply(edit).unwrap();
            let (mut engine, _input) = engine(doc);
            let original = image(&mut engine, 0);
            type Operation = Box<dyn Fn(&mut Engine)>;
            let mut steps: Vec<(&str, Operation)> = vec![
                ("Merge Down", Box::new(|engine: &mut Engine| { merge(engine, MergeKind::Down); })),
                ("Merge Visible", Box::new(|engine: &mut Engine| { merge(engine, MergeKind::Visible); })),
                ("Stamp Visible", Box::new(|engine: &mut Engine| { merge(engine, MergeKind::Stamp); })),
                ("Flatten Image", Box::new(|engine: &mut Engine| { merge(engine, MergeKind::Flatten); })),
            ];
            if space == BlendSpace::Perceptual {
                steps.push(("Frequency Separation", Box::new(move |engine: &mut Engine| {
                    let filters = SeparationFilters::new(bundled_effect_catalog(), 6.).unwrap();
                    let plan = engine.document().separation_plan(photo, &filters, ["Frequency Separation", "Low", "High"].map(std::sync::Arc::from)).unwrap();
                    engine.insert_with_operations(plan.edits, plan.operations, None).unwrap();
                })));
            }
            for (name, step) in steps {
                let what = format!("{depth:?} {space:?} {name}");
                step(&mut engine);
                let changed = image(&mut engine, 1);
                for (_, _, source) in engine.document().artwork.paint.iter() {
                    for tile in source.raster.wait_data().unwrap().tiles.values() {
                        tile.wait_backing().unwrap_or_else(|e| panic!("{what}: tile did not save: {e}"));
                    }
                }
                let bytes = package_bytes(engine.document());
                let (mut reopened, _) = support::engine(reopen(&bytes));
                image(&mut reopened, 0).assert_near(&changed, TOLERANCE, &format!("{what}: reopened"));
                assert!(engine.undo().unwrap());
                image(&mut engine, 2).assert_eq(&original, &format!("{what}: undo"));
            }
        }
    }
}

#[test]
fn star_and_path_respect_selection() {
    use layer_ui::{CommandId, FigurePaint, FigureShape, LayerAction, LayerCanvasTool, Platform, UiAction, UiSession};
    let size = [320u32, 240];
    let make_session = |selection: Selection| {
        let mut doc = named_document(&["Paint"], size, BlendSpace::Linear);
        let paint_layer = named_occurrence(&doc, "Paint");
        paint_mut(&mut doc, paint_layer).base = Some(layer_core::authored::PaintBase::new(
            color::source::rgba8_source(size, |_, _| [20, 80, 180, 255]).into(),
        ));
        doc.working.selection = Some(selection);
        let gpu = layer_render_wgpu::WgpuRasterizer::new_native_headless(doc.composition().color)
            .expect("physical GPU required");
        UiSession::new(gpu, doc, size, Platform::Gtk).unwrap()
    };
    let settle_ui = |s: &mut UiSession<layer_render_wgpu::WgpuRasterizer>, t: &mut u64| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            *t += 16_000_000;
            let _ = s.frame(*t, *t).unwrap();
            if !s.engine().has_pending_document_edits() && !s.engine().raster_backing_pending() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "session edits did not settle");
            std::thread::yield_now();
        }
    };
    let to_surface = |s: &UiSession<layer_render_wgpu::WgpuRasterizer>, [x, y]: [f32; 2]| {
        let [a, b, c, d, tx, ty] = s.state().camera.document_to_surface();
        Point { x: a * x + c * y + tx, y: b * x + d * y + ty }
    };
    let pen = |s: &UiSession<layer_render_wgpu::WgpuRasterizer>, seq: u64, phase: layer_engine::PenPhase, at: [f32; 2], ts: u64| layer_engine::PenEvent {
        device_id: 1,
        sequence: seq,
        timestamp_ns: ts,
        view_revision: s.state().camera.revision,
        surface_position: to_surface(s, at),
        pressure: 1.,
        tilt_radians: [0.; 2],
        twist_radians: 0.,
        distance: 0.,
        phase,
        tool: layer_engine::ToolKind::Pen,
        flags: layer_engine::SampleFlags::PRIMARY,
    };
    let half = || Selection::polygon(vec![
        Point { x: 0., y: 0. },
        Point { x: 160., y: 0. },
        Point { x: 160., y: 240. },
        Point { x: 0., y: 240. },
    ]).unwrap();
    let draw_star = |s: &mut UiSession<layer_render_wgpu::WgpuRasterizer>, t: &mut u64| {
        let _ = s.dispatch(UiAction::SetColor { rgba: [0.95, 0.05, 0.05, 1.] }).unwrap();
        let _ = s.dispatch(UiAction::Layer {
            action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Star, paint: FigurePaint::Fill } },
        }).unwrap();
        s.pen(pen(s, 1, layer_engine::PenPhase::Down, [40., 20.], *t + 1_000_000));
        s.pen(pen(s, 2, layer_engine::PenPhase::Move, [300., 220.], *t + 2_000_000));
        s.pen(pen(s, 3, layer_engine::PenPhase::Up, [300., 220.], *t + 3_000_000));
        settle_ui(s, t);
    };
    let pixel_diff = |a: &[u8], b: &[u8], x: u32, y: u32| -> u8 {
        let i = ((y * size[0] + x) * 4) as usize;
        (0..4).map(|c| a[i + c].abs_diff(b[i + c])).max().unwrap()
    };

    for inverted in [false, true] {
        let mut selection = half();
        selection.inverted = inverted;
        let mut s = make_session(selection);
        let mut t = 0u64;
        settle_ui(&mut s, &mut t);
        let before = s.renderer_mut().readback_srgb_rgba8().unwrap();
        draw_star(&mut s, &mut t);
        let after = s.renderer_mut().readback_srgb_rgba8().unwrap();
        let (mut painted_inside, mut painted_far_tile, mut changed_outside) = (0usize, 0usize, 0usize);
        for y in 0..size[1] {
            for x in 0..size[0] {
                let i = ((y * size[0] + x) * 4) as usize;
                let inside = if inverted { x >= 160 } else { x < 160 };
                if inside {
                    if after[i] > 180 && after[i + 2] < 80 {
                        painted_inside += 1;
                        if x >= 256 { painted_far_tile += 1; }
                    }
                } else if pixel_diff(&before, &after, x, y) > 1 {
                    changed_outside += 1;
                }
            }
        }
        assert!(painted_inside > 1000, "star inverted={inverted}: must paint inside selection, got {painted_inside}");
        if inverted {
            assert!(painted_far_tile > 20, "star inverted: must paint on tiles outside selection bounds, got {painted_far_tile}");
        }
        assert_eq!(changed_outside, 0, "star inverted={inverted}: nothing may change outside selection, got {changed_outside}");
    }

    let stride = (size[0] / 4) as usize;
    let mut words = vec![0u32; stride * size[1] as usize];
    for y in 0..size[1] as usize {
        for x in 0..size[0] as usize {
            let cov: u8 = if x < 144 { 255 } else if x >= 176 { 0 } else { ((176 - x) * 255 / 32) as u8 };
            words[y * stride + x / 4] |= u32::from(cov) << ((x % 4) * 8);
        }
    }
    let feathered = Selection::pixels(std::sync::Arc::new(
        layer_core::SelectionPixels::bytes(size, [0, 0, size[0], size[1]], words).unwrap(),
    ));
    let mut s = make_session(feathered);
    let mut t = 0u64;
    settle_ui(&mut s, &mut t);
    let before = s.renderer_mut().readback_srgb_rgba8().unwrap();
    draw_star(&mut s, &mut t);
    let after = s.renderer_mut().readback_srgb_rgba8().unwrap();
    let (mut full_inside, mut blended_band, mut changed_outside) = (0usize, 0usize, 0usize);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let i = ((y * size[0] + x) * 4) as usize;
            if x < 144 {
                if after[i] > 180 && after[i + 2] < 80 { full_inside += 1; }
            } else if x < 176 {
                if after[i] > 60 && after[i] < 190 && after[i + 2] > 60 && after[i + 2] < 160 { blended_band += 1; }
            } else if pixel_diff(&before, &after, x, y) > 1 {
                changed_outside += 1;
            }
        }
    }
    assert!(full_inside > 1000, "feathered star must paint solid inside, got {full_inside}");
    assert!(blended_band > 100, "feathered star must blend across feather band, got {blended_band}");
    assert_eq!(changed_outside, 0, "feathered star must not change outside, got {changed_outside}");

    let mut s = make_session(half());
    let mut t = 0u64;
    settle_ui(&mut s, &mut t);
    let before = s.renderer_mut().readback_srgb_rgba8().unwrap();
    let _ = s.dispatch(UiAction::SetColor { rgba: [0.95, 0.05, 0.05, 1.] }).unwrap();
    let _ = s.dispatch(UiAction::Layer {
        action: LayerAction::Tool { tool: LayerCanvasTool::Figure { shape: FigureShape::Path, paint: FigurePaint::Fill } },
    }).unwrap();
    for (i, at) in [[60., 40.], [280., 120.], [60., 200.]].into_iter().enumerate() {
        let seq = 10 + i as u64 * 2;
        s.pen(pen(&s, seq, layer_engine::PenPhase::Down, at, t + 1_000_000));
        s.pen(pen(&s, seq + 1, layer_engine::PenPhase::Up, at, t + 2_000_000));
        t += 16_000_000;
        let _ = s.frame(t, t).unwrap();
    }
    let _ = s.dispatch(UiAction::Invoke { command: CommandId::FinishPath }).unwrap();
    settle_ui(&mut s, &mut t);
    let after = s.renderer_mut().readback_srgb_rgba8().unwrap();
    let (mut painted_inside, mut changed_outside) = (0usize, 0usize);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let i = ((y * size[0] + x) * 4) as usize;
            if x < 160 {
                if after[i] > 180 && after[i + 2] < 80 { painted_inside += 1; }
            } else if pixel_diff(&before, &after, x, y) > 1 {
                changed_outside += 1;
            }
        }
    }
    assert!(painted_inside > 1000, "path tool must paint inside selection, got {painted_inside}");
    assert_eq!(changed_outside, 0, "path tool must not change outside selection, got {changed_outside}");
}
