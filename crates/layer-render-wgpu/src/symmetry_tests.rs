use super::*;
use crate::layer_tests::placement::{occurrence_id, paint_document};
use crate::taper_tests::{draw, engine, settle, stroke};
use layer_core::{BrushSnapshot, BrushStabilization, BrushTaper, DefaultBrushPreset, Point, Ruler, RulerGeometry, SymmetryMode, authored::PortableId, default_brush};
use layer_engine::{CanvasEngine, InputProducer, PenEvent};

const EXTENT: [u32; 2] = [512, 512];
pub(crate) type Canvas = (InputProducer<PenEvent>, Box<CanvasEngine<WgpuRasterizer>>);

fn guide(mode: SymmetryMode, sections: u8) -> RulerGeometry { guide_at(256., mode, sections) }

pub(crate) fn guide_at(middle: f32, mode: SymmetryMode, sections: u8) -> RulerGeometry {
    RulerGeometry::Symmetry { center: Point { x: middle, y: middle }, end: Point { x: middle, y: 0. }, mode, sections }
}

pub(crate) fn set_guide(canvas: &mut Canvas, geometry: Option<RulerGeometry>) {
    let rulers = geometry.map(|geometry| Ruler::new(PortableId::random(), geometry)).into_iter().collect();
    let edit = canvas.1.document().ruler_edit(rulers).unwrap();
    canvas.1.apply_edit(edit).unwrap();
    settle(&mut canvas.1);
}

fn canvas(feedback: bool) -> Canvas { canvas_of(EXTENT, feedback) }

pub(crate) fn canvas_of(extent: [u32; 2], feedback: bool) -> Canvas {
    let mut document = paint_document(extent, "symmetry");
    let select = document.select_occurrence_edit(occurrence_id(&document)).unwrap();
    document.apply(select).unwrap();
    let mut canvas = engine(document, default_brush(DefaultBrushPreset::GPen), extent, feedback);
    canvas.1.set_ruler_snapping(Some(12.));
    canvas
}

fn plain(preset: DefaultBrushPreset, diameter: f32) -> BrushSnapshot {
    let mut brush = default_brush(preset);
    brush.diameter = diameter;
    brush.color_rgba_linear = [0.6, 0.1, 0.02, 1.];
    brush.stabilization = BrushStabilization { strength: 0., ..brush.stabilization };
    brush.taper = BrushTaper::default();
    brush.grain = None;
    if let Some(second) = &mut brush.second_brush { second.brush.grain = None; }
    if let Some(contact) = &mut brush.contact {
        (contact.paper, contact.edge_roughness) = (0., 0.);
    }
    brush
}

fn painted(canvas: &mut Canvas, brush: BrushSnapshot, events: &[PenEvent]) -> Vec<u8> {
    canvas.1.set_brush(brush).unwrap();
    settle(&mut canvas.1);
    draw(&mut canvas.1, &mut canvas.0, events, 5);
    pixels(canvas)
}

fn pixels(canvas: &mut Canvas) -> Vec<u8> { canvas.1.backend_mut().readback_srgb_rgba8().unwrap() }

fn wave(first: u64, from: [f32; 2], to: [f32; 2]) -> Vec<PenEvent> {
    stroke(first, 60, |t| ([from[0] + (to[0] - from[0]) * t, from[1] + (to[1] - from[1]) * t + 40. * (t * 7.).sin()], 0.4 + 0.5 * (t * 3.).sin()))
}

fn differences(a: &[u8], side: usize, limit: f32, image: impl Fn(usize, usize) -> [usize; 2]) -> (usize, f32) {
    patches_apart(a, a, side, limit, image)
}

fn patches_apart(a: &[u8], b: &[u8], side: usize, limit: f32, image: impl Fn(usize, usize) -> [usize; 2]) -> (usize, f32) {
    let [width, height] = [(a.len() / 4).isqrt(); 2];
    let over_white = |picture: &[u8], x: usize, y: usize| {
        let pixel = &picture[(y * width + x) * 4..][..4];
        let alpha = f32::from(pixel[3]) / 255.;
        [0, 1, 2].map(|c| f32::from(pixel[c]) * alpha + 255. * (1. - alpha))
    };
    let mut found = (0, 0f32);
    for top in (0..height).step_by(side) {
        for left in (0..width).step_by(side) {
            let mut sums = [0f32; 3];
            for (x, y) in (top..top + side).flat_map(|y| (left..left + side).map(move |x| (x, y))) {
                let [u, v] = image(x, y);
                let (own, other) = (over_white(a, x, y), over_white(b, u, v));
                for c in 0..3 { sums[c] += own[c] - other[c]; }
            }
            let worst = sums.into_iter().fold(0f32, |worst, sum| worst.max(sum.abs() / (side * side) as f32));
            if worst > limit { found.0 += 1; }
            found.1 = found.1.max(worst);
        }
    }
    found
}

fn undo(canvas: &mut Canvas) {
    for _ in 0..1200 {
        match canvas.1.undo() {
            Err(layer_core::DocumentError::InvalidLayerOperation("Raster backing is busy; retry the edit")) => {
                canvas.1.render_frame().unwrap();
                canvas.1.backend_mut().wait_idle().unwrap();
            }
            undone => { assert!(undone.unwrap()); settle(&mut canvas.1); return; }
        }
    }
    panic!("undo stayed busy");
}

fn mirror_images(presets: impl Iterator<Item = DefaultBrushPreset>, side: usize, limit: f32) {
    copies_match((SymmetryMode::Mirror, 2), |x, y| [511 - x, y], presets, side, limit);
}

fn underpainted(geometry: RulerGeometry) -> Canvas {
    let mut canvas = canvas(false);
    set_guide(&mut canvas, Some(geometry));
    let mut ink = plain(DefaultBrushPreset::GPen, 60.);
    for (row, (color, soft)) in [([0.05, 0.3, 0.6, 1.], false), ([0.7, 0.5, 0.05, 1.], false), ([0.1, 0.4, 0.1, 1.], true)].into_iter().enumerate() {
        if soft { ink = plain(DefaultBrushPreset::Airbrush, 160.); }
        ink.color_rgba_linear = color;
        let y = 130. + 80. * row as f32;
        painted(&mut canvas, ink.clone(), &wave(100 * (1 + row as u64), [70., y], [270., y + 30.]));
    }
    canvas
}

fn copies_match((mode, sections): (SymmetryMode, u8), image: fn(usize, usize) -> [usize; 2], presets: impl Iterator<Item = DefaultBrushPreset>, side: usize, limit: f32) {
    let mut canvas = underpainted(guide(mode, sections));
    let before = pixels(&mut canvas);
    assert_eq!(differences(&before, 1, 2., image).0, 0, "the paint underneath has matching copies");
    let mut failures = Vec::new();
    for (index, preset) in presets.enumerate() {
        let after = painted(&mut canvas, plain(preset, 36.), &wave(1000 * (index as u64 + 1), [90., 170.], [310., 330.]));
        let found = differences(&after, side, limit, image);
        if after == before { failures.push(format!("{preset:?} painted nothing")); }
        if found.0 > 0 { failures.push(format!("{preset:?}: {} patches, up to {}", found.0, found.1)); }
        undo(&mut canvas);
        assert!(pixels(&mut canvas) == before, "{preset:?}: one undo removes every copy");
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

fn presets(of: impl Fn(&BrushSnapshot) -> bool) -> impl Iterator<Item = DefaultBrushPreset> {
    DefaultBrushPreset::ALL.into_iter().filter(move |preset| of(&default_brush(*preset)))
}

#[test]
fn dry_contacts_paint_mirror_images() {
    mirror_images(presets(|brush| !brush.is_stamp() && brush.execution == BrushExecution::Dry), 1, 2.);
}

#[test]
fn moving_paint_leaves_mirror_images() {
    let moving = |brush: &BrushSnapshot| brush.execution == BrushExecution::Smudge;
    let on_page_grid = |brush: &BrushSnapshot| matches!(brush.blender.kind, layer_core::BlenderKind::Dither | layer_core::BlenderKind::Scatter);
    mirror_images(presets(|brush| moving(brush) && !on_page_grid(brush)), 4, 2.);
    mirror_images(presets(|brush| moving(brush) && on_page_grid(brush)), 64, 3.);
}

#[test]
fn a_painterly_stroke_breaks_ties_the_same_way_on_both_sides() {
    let mut canvas = underpainted(guide(SymmetryMode::Mirror, 2));
    let brush = plain(DefaultBrushPreset::PainterlyBlender, 36.);
    for (first, from, to) in [(2000, [63., 122.], [234., 355.]), (4000, [69., 126.], [242., 345.])] {
        let after = painted(&mut canvas, brush.clone(), &wave(first, from, to));
        let found = differences(&after, 4, 2., |x, y| [511 - x, y]);
        assert_eq!(found.0, 0, "{from:?} to {to:?}: up to {}", found.1);
        undo(&mut canvas);
    }
}

#[test]
fn stamps_paint_mirror_images() {
    mirror_images(presets(BrushSnapshot::is_stamp), 2, 3.);
}

#[test]
fn watercolor_paints_mirror_images() {
    use DefaultBrushPreset::*;
    let colorless_or_grainy = [ClearWater, LiftingBrush, DryBrush];
    let washes = presets(|brush| brush.execution == BrushExecution::Watercolor).filter(move |preset| !colorless_or_grainy.contains(preset));
    mirror_images(washes, 64, 3.);
}

#[test]
fn liquify_moves_mirror_images() {
    let warps = |brush: &BrushSnapshot| brush.execution == BrushExecution::Liquify && brush.deform.mode != layer_core::LiquifyMode::Reconstruct;
    mirror_images(presets(warps), 4, 2.);
}

#[test]
fn turned_liquify_matches() {
    use DefaultBrushPreset::*;
    copies_match((SymmetryMode::Mirror, 16), quarter, [LiquifyPush, LiquifyTwirl, LiquifyPinch].into_iter(), 8, 3.);
}

fn quarter(x: usize, y: usize) -> [usize; 2] { [511 - y, x] }

#[test]
fn turned_contacts_match() {
    use DefaultBrushPreset::*;
    for sections in [(SymmetryMode::Rotate, 4), (SymmetryMode::Mirror, 16)] {
        copies_match(sections, quarter, [GPen, Pencil, Chalk, Airbrush].into_iter(), 1, 3.);
    }
}

#[test]
fn turned_paint_matches() {
    use DefaultBrushPreset::*;
    copies_match((SymmetryMode::Mirror, 16), quarter, [WetRound, Smudge, Marbling].into_iter(), 8, 3.);
}

#[test]
fn turned_washes_match() {
    copies_match((SymmetryMode::Mirror, 8), quarter, std::iter::once(DefaultBrushPreset::WatercolorWash), 32, 4.);
}

#[test]
fn a_stroke_along_the_axis_lays_what_one_stroke_lays() {
    use DefaultBrushPreset::*;
    let mut canvas = canvas(false);
    let down = |first| stroke(first, 60, |t| ([256., 100. + 300. * t], 0.7));
    for (index, preset) in [GPen, Pencil, Airbrush, WetRound, Smudge, WatercolorWash, LiquifyPush, LiquifyPinch].into_iter().enumerate() {
        let first = 10_000 * (index as u64 + 1);
        let brush = plain(preset, 60.);
        let mut results = [None, Some(guide(SymmetryMode::Mirror, 2))].into_iter().enumerate().map(|(turn, geometry)| {
            set_guide(&mut canvas, None);
            let mut ink = plain(GPen, 80.);
            ink.color_rgba_linear = [0.05, 0.3, 0.6, 1.];
            painted(&mut canvas, ink, &stroke(first + 1000 * turn as u64, 40, |t| ([150. + 212. * t, 250.], 1.)));
            set_guide(&mut canvas, geometry);
            let after = painted(&mut canvas, brush.clone(), &down(first + 1000 * turn as u64 + 100));
            for _ in 0..2 + usize::from(geometry.is_some()) { undo(&mut canvas); }
            after
        });
        let [once, twice] = [results.next().unwrap(), results.next().unwrap()];
        let side = if preset == WatercolorWash { 32 } else { 4 };
        let found = patches_apart(&once, &twice, side, 3., |x, y| [x, y]);
        assert_eq!(found.0, 0, "{preset:?}: {found:?}");
    }
}

#[test]
fn a_mirrored_wet_edge_rims_each_arm_and_none_where_they_meet() {
    let draws = |preset, guided: bool, wet_edge: f32, events: &[PenEvent]| {
        let mut canvas = canvas(false);
        set_guide(&mut canvas, guided.then(|| guide(SymmetryMode::Mirror, 2)));
        let mut brush = plain(preset, 60.);
        (brush.opacity, brush.rendering.wet_edge) = (0.5, wet_edge);
        painted(&mut canvas, brush, events)
    };
    for preset in [DefaultBrushPreset::Paintbrush, DefaultBrushPreset::Chisel] {
        let arm = wave(1, [100., 150.], [170., 350.]);
        let [plain, alone] = [0., 1.].map(|wet_edge| draws(preset, false, wet_edge, &arm));
        assert!(patches_apart(&plain, &alone, 2, 10., |x, y| [x, y]).0 > 100, "{preset:?}: the edge shows");
        let found = patches_apart(&draws(preset, true, 1., &arm), &alone, 2, 3., |x, y| [x.min(511 - x), y]);
        assert_eq!(found.0, 0, "{preset:?}: each arm has the edge of one stroke: {found:?}");

        let darkest = |guided, length: f32| {
            let across = stroke(1, 60, |t| ([120. + length * t, 256.], 1.));
            let [plain, edged] = [0., 1.].map(|wet_edge| draws(preset, guided, wet_edge, &across));
            (300..380).map(|x| (256 * 512 + x) * 4 + 3).map(|alpha| edged[alpha].abs_diff(plain[alpha])).max().unwrap()
        };
        let [end, joined, unbroken] = [(false, 200.), (true, 200.), (false, 320.)].map(|(guided, length)| darkest(guided, length));
        assert!(joined <= unbroken + 1 && end > unbroken + 20, "{preset:?}: inside the other arm {joined}, in one long stroke {unbroken}, at a bare end {end}");
    }
}

#[test]
fn sixteen_copies_pull_paint_across_the_center() {
    let mut canvas = canvas_of([2048; 2], false);
    set_guide(&mut canvas, Some(guide_at(1024., SymmetryMode::Mirror, 16)));
    painted(&mut canvas, plain(DefaultBrushPreset::GPen, 240.), &wave(100, [60., 600.], [1800., 900.]));
    let mut brush = plain(DefaultBrushPreset::WetRound, 900.);
    (brush.wet_mix.pull, brush.spacing) = (1., 0.5);
    let dashes = stroke(1000, 5, |t| ([100. + 1800. * t, 700. + 600. * t], 0.8));
    let after = painted(&mut canvas, brush, &dashes);
    assert_eq!(differences(&after, 8, 8., |x, y| [2047 - x, y]).0, 0);
}

fn mask_coverage(canvas: &Canvas, target: layer_core::SourceTarget) -> Vec<f32> {
    let mut coverage = vec![0f32; 512 * 512];
    for [px, py] in [[0, 0], [1, 0], [0, 1], [1, 1]] {
        let page = crate::test_support::mask_page_bytes(canvas.1.backend(), target, [px, py]);
        for (at, value) in page.as_chunks::<4>().0.iter().enumerate() {
            coverage[(py as usize * 256 + at / 256) * 512 + px as usize * 256 + at % 256] = f32::from_le_bytes(*value);
        }
    }
    coverage
}

#[test]
fn mask_painting_leaves_mirror_images() {
    use DefaultBrushPreset::*;
    let mut document = paint_document(EXTENT, "masked symmetry");
    let mut mask = crate::layer_tests::placement::reveal_all(EXTENT, [0; 2]);
    mask.source.default_coverage = 0.;
    crate::layer_tests::placement::set_mask(&mut document, mask);
    let target = layer_core::SourceTarget::Coverage(crate::layer_tests::placement::mask_snapshot(&document).target);
    let mut working = document.working.clone();
    (working.occurrence, working.target) = (Some(occurrence_id(&document)), Some(target));
    document.apply(layer_core::Edit::Working(working)).unwrap();
    let mut canvas = engine(document, default_brush(GPen), EXTENT, false);
    canvas.1.set_ruler_snapping(Some(12.));
    for (index, preset) in [GPen, Pencil, Chalk, Airbrush].into_iter().enumerate() {
        let first = 10_000 * (index as u64 + 1);
        let mut brush = plain(preset, 40.);
        brush.color_rgba_linear = [1.; 4];
        set_guide(&mut canvas, Some(guide(SymmetryMode::Mirror, 2)));
        painted(&mut canvas, brush.clone(), &wave(first, [90., 170.], [310., 330.]));
        let coverage = mask_coverage(&canvas, target);
        assert!(coverage.iter().any(|v| *v > 0.2), "{preset:?} paints the mask");
        let worst = (0..coverage.len()).map(|at| (coverage[at] - coverage[at / 512 * 512 + 511 - at % 512]).abs()).fold(0f32, f32::max);
        assert!(worst < 0.01, "{preset:?}: the mask's halves differ by {worst}");
        undo(&mut canvas);
        let along = |first| stroke(first, 60, |t| ([256., 100. + 300. * t], 0.7));
        painted(&mut canvas, brush.clone(), &along(first + 1000));
        let twice = mask_coverage(&canvas, target);
        undo(&mut canvas);
        set_guide(&mut canvas, None);
        painted(&mut canvas, brush, &along(first + 2000));
        let once = mask_coverage(&canvas, target);
        undo(&mut canvas);
        let worst = once.iter().zip(&twice).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(worst < 0.02, "{preset:?}: a stroke along the axis covers {worst} more than one stroke");
    }
}

type Image = fn(usize, usize) -> [usize; 2];

const UNITED: [(SymmetryMode, u8, &[Image]); 3] = [
    (SymmetryMode::Mirror, 2, &[|x, y| [511 - x, y]]),
    (SymmetryMode::Rotate, 4, &[|x, y| [511 - y, x], |x, y| [511 - x, 511 - y], |x, y| [y, 511 - x]]),
    (SymmetryMode::Mirror, 4, &[|x, y| [511 - x, y], |x, y| [511 - x, 511 - y], |x, y| [x, 511 - y]]),
];
const INK: [f32; 4] = [0.6, 0.1, 0.02, 0.5];

fn alphas(canvas: &mut Canvas, selection: Option<layer_core::Selection>, kind: layer_core::RasterOperationKind) -> Vec<u8> {
    let document = canvas.1.document();
    let target = document.drawing_content().unwrap();
    let mut coverage = layer_core::CoverageSnapshot::reveal_all(document.artwork.coverage.next_handle(), EXTENT, [0; 2]);
    if selection.is_some() { (coverage.source.default_coverage, coverage.selection) = (0., selection); }
    canvas.1.append_raster_operation(target, layer_core::RasterOperation { placement: layer_core::Affine::IDENTITY, coverage, kind }).unwrap();
    settle(&mut canvas.1);
    pixels(canvas).as_chunks::<4>().0.iter().map(|pixel| pixel[3]).collect()
}

fn unites(name: &str, one: &[u8], all: &[u8], images: &[Image]) {
    for (index, &found) in all.iter().enumerate() {
        let (x, y) = (index % 512, index / 512);
        let copies = images.iter().map(|image| image(x, y)).map(|[u, v]| one[v * 512 + u]).chain([one[index]]);
        let (least, most) = copies.fold((0, 0), |(most, sum), a| (a.max(most), sum + u32::from(a)));
        assert!(found + 2 >= least && u32::from(found) <= most.min(128) + 2, "{name} at {x},{y}: {found}, one copy {least}, all {most}");
    }
}

#[test]
fn shapes_and_fills_unite_their_copies() {
    use layer_core::{Figure, FigurePaint, FigureShape, RasterOperationKind, Selection};
    let point = |[x, y]: [f32; 2]| Point { x, y };
    let figure = |shape, paint, symmetry| RasterOperationKind::Figure(Figure {
        shape, paint, start: point([120.3, 140.8]), end: point([302.6, 231.2]), width: 9., colors: [INK; 2], alpha_locked: false, erase: false, symmetry,
    });
    let fill = |symmetry: Option<layer_core::Symmetry>| {
        let lasso = Selection::polygon([[90.13, 120.37], [330.41, 260.23], [310.17, 90.61], [140.59, 300.29], [200.83, 330.71]].map(point).to_vec()).unwrap();
        let kind = RasterOperationKind::Fill { edges: None, underfill: None, texture: Default::default(), color: INK, alpha_locked: false };
        (Some(match symmetry { Some(guide) => lasso.repeated(guide), None => lasso }), kind)
    };
    let mut canvas = canvas(false);
    let mut draw = |selection, kind| { let found = alphas(&mut canvas, selection, kind); undo(&mut canvas); found };
    for (mode, sections, images) in UNITED {
        let symmetry = guide(mode, sections).symmetry();
        for (name, shape, paint) in [
            ("line", FigureShape::Line, FigurePaint::Outline), ("outline", FigureShape::Rectangle, FigurePaint::Outline),
            ("rectangle", FigureShape::Rectangle, FigurePaint::Fill), ("both", FigureShape::Ellipse, FigurePaint::Both),
        ] {
            let name = format!("{name} {mode:?} {sections}");
            unites(&name, &draw(None, figure(shape, paint, None)), &draw(None, figure(shape, paint, symmetry)), images);
        }
        let (one, all) = (fill(None), fill(symmetry));
        unites(&format!("lasso {mode:?} {sections}"), &draw(one.0, one.1), &draw(all.0, all.1), images);
    }
}

#[test]
fn a_selection_clips_repeated_shapes_and_erasing_removes_each_copy() {
    use layer_core::{Figure, FigurePaint, FigureShape, RasterOperationKind, Selection};
    let mut canvas = canvas(false);
    let shape = |erase| RasterOperationKind::Figure(Figure {
        shape: FigureShape::Rectangle, paint: FigurePaint::Fill, start: Point { x: 100., y: 100. }, end: Point { x: 200., y: 200. }, width: 1.,
        colors: [[0.1, 0.2, 0.3, 1.]; 2], alpha_locked: false, erase, symmetry: guide(SymmetryMode::Mirror, 2).symmetry(),
    });
    let at = |picture: &[u8], x: usize| picture[150 * 512 + x];
    let right = Selection::polygon([[300., 0.], [512., 0.], [512., 512.], [300., 512.]].map(|[x, y]| Point { x, y }).to_vec()).unwrap();
    let clipped = alphas(&mut canvas, Some(right), shape(false));
    assert_eq!([at(&clipped, 150), at(&clipped, 256), at(&clipped, 361)], [0, 0, 255]);
    let both = alphas(&mut canvas, None, shape(false));
    assert_eq!([at(&both, 150), at(&both, 361)], [255; 2]);
    assert!(alphas(&mut canvas, None, shape(true)).iter().all(|&a| a == 0));
}
