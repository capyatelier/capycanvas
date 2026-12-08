//! Continuous transform drags over 24-megapixel paint and photo layers: a new
//! moving transform every frame, then the frames that release it, with CPU
//! submission, GPU execution and serialized completion kept apart.
use super::*;
use super::placement::{paint_document, paint_mut, target, set_source};
use layer_core::{Document, authored::*};
use layer_core::color::{ColorProfile, DocumentColor, RgbSpace, SampleDepth, source::*};
use layer_core::raster::{RasterData, RasterPlane, RasterRevision, RasterTile, TileBlob, TileKey};
use layer_core::{Affine, ImageTransform, Interpolation, MeshMap, Projective, LayerPlacement};
use std::time::Instant;

const EXTENT: [u32; 2] = [6000, 4000];
const FRAMES: usize = 200;
const WARMUP: usize = 40;

type Case = (&'static str, fn(f32) -> LayerPlacement, Interpolation);

fn bounds() -> layer_core::Rect {
    layer_core::Rect {
        min: Point::default(),
        max: Point { x: EXTENT[0] as f32, y: EXTENT[1] as f32 },
    }
}

fn center() -> Point {
    Point {
        x: EXTENT[0] as f32 * 0.5,
        y: EXTENT[1] as f32 * 0.5,
    }
}

fn affine(t: f32) -> LayerPlacement {
    LayerPlacement::from_affine(Affine::around(
        center(),
        [0.9 + t.sin() * 0.05; 2],
        0.1 + t.cos() * 0.02,
        Point {
            x: t.sin() * 40.,
            y: t.cos() * 30.,
        },
    ))
}

fn perspective(t: f32, depth: f32) -> LayerPlacement {
    let [w, h] = EXTENT.map(|v| v as f32);
    let inset = w * depth * 0.5;
    let quad = [
        [inset + t.sin() * 60., 150.],
        [w - inset + t.cos() * 40., 100. + t.sin() * 50.],
        [w - 100., h - 80.],
        [120. + t.cos() * 30., h - 60.],
    ];
    LayerPlacement::from_projective(Projective::rect_to_quad(bounds(), quad.map(|[x, y]| Point { x, y })).unwrap())
}

/// A mesh seeded from a keystone with two nodes dragged, as a Warp drag moves
/// one handle every frame.
fn warp(t: f32, cells: [u16; 2]) -> LayerPlacement {
    let [w, h] = EXTENT.map(|v| v as f32);
    let keystone = Projective::rect_to_quad(
        bounds(),
        [
            [300., 150.],
            [w - 250., 100.],
            [w - 100., h - 80.],
            [120., h - 60.],
        ]
        .map(|[x, y]| Point { x, y }),
    )
    .unwrap();
    let columns = u32::from(cells[0]) + 1;
    let mesh = MeshMap::fit(bounds(), cells, |p| keystone.map(p))
        .unwrap()
        .move_node(
            columns + 1,
            Point {
                x: 400. * t.sin(),
                y: 250. * t.cos(),
            },
        )
        .unwrap()
        .move_node(
            columns * 2 - 2,
            Point {
                x: -300. * t.cos(),
                y: 180.,
            },
        )
        .unwrap();
    layer_core::LayerPlacement { mesh: Some(std::sync::Arc::new(mesh)), ..Default::default() }
}

const CASES: [Case; 9] = {
    use Interpolation::*;
    [
        ("affine bilinear", affine, Linear),
        ("perspective bilinear", |t| perspective(t, 0.3), Linear),
        ("deep perspective bilinear", |t| perspective(t, 0.9), Linear),
        ("affine bicubic", affine, Bicubic),
        ("perspective bicubic", |t| perspective(t, 0.3), Bicubic),
        ("deep perspective bicubic", |t| perspective(t, 0.9), Bicubic),
        (
            "quarter scale bicubic",
            |t| LayerPlacement::from_affine(Affine::around(center(), [0.25 + t.sin() * 0.01; 2], t.cos() * 0.02, Point::default())),
            Bicubic,
        ),
        ("3x3 warp bicubic", |t| warp(t, [3, 3]), Bicubic),
        ("5x5 warp bicubic", |t| warp(t, [5, 5]), Bicubic),
    ]
};

/// Free drags translate the selected photo; Distort drags one corner; Warp
/// drags one node.
const NATIVE_CASES: [Case; 3] = {
    use Interpolation::Bicubic;
    [
        ("free", |t| LayerPlacement::from_affine(Affine::translation(corner(t))), Bicubic),
        (
            "distort",
            |t| {
                let [w, h] = EXTENT.map(|v| v as f32);
                let corners = [corner(t), Point { x: w, y: 0. }, Point { x: w, y: h }, Point { x: 0., y: h }];
                LayerPlacement::from_projective(Projective::rect_to_quad(bounds(), corners).unwrap())
            },
            Bicubic,
        ),
        (
            "warp",
            |t| {
                let node = Point { x: EXTENT[0] as f32 * 0.08 * t.sin(), y: EXTENT[1] as f32 * 0.06 * (t * 1.3).sin() };
                layer_core::LayerPlacement { mesh: Some(std::sync::Arc::new(MeshMap::identity(bounds(), [4, 4]).unwrap().move_node(6, node).unwrap())), ..Default::default() }
            },
            Bicubic,
        ),
    ]
};

/// Where a native drag moves the photo's top-left corner.
fn corner(t: f32) -> Point {
    Point { x: EXTENT[0] as f32 * 0.17 * t.sin(), y: EXTENT[1] as f32 * 0.13 * (t * 1.3).sin() }
}

/// A source drag in a scene, shown in `view`, `step` apart per frame.
/// A native drag first draws until the transform is prepared and times every
/// frame of its release; otherwise only the first release frame is timed.
struct Workload<'a> {
    label: &'a str,
    scene: SceneView<'a>,
    target: SourceTarget,
    view: ViewState,
    step: f32,
    native: bool,
}

fn submit(r: &mut WgpuRasterizer, work: &Workload<'_>, reset: bool) {
    r.submit(FramePacket {
        view: work.view,
        reset_layers: reset,
        composite_all: reset,
        ..packet(work.scene, EXTENT)
    })
    .unwrap();
}

/// Milliseconds of each frame showing `preview`, until the renderer has no
/// pending work or after `limit` frames.
fn frames(r: &mut WgpuRasterizer, work: &Workload<'_>, preview: &layer_render::TransformPreview, limit: usize) -> Vec<f64> {
    let mut times = Vec::new();
    loop {
        let start = Instant::now();
        r.set_transform_preview(Some(preview)).unwrap();
        submit(r, work, false);
        r.wait_idle().unwrap();
        times.push(start.elapsed().as_secs_f64() * 1000.);
        if r.next_frame()!=layer_render::FrameDemand::Work || times.len() >= limit {
            return times;
        }
    }
}

fn percentiles(mut values: Vec<f64>) -> [f64; 3] {
    values.sort_by(f64::total_cmp);
    [0.5, 0.95, 0.99].map(|p| values[(values.len() as f64 * p).ceil() as usize - 1])
}

/// Drag each case's transform across FRAMES frames of one transaction.
fn drag(r: &mut WgpuRasterizer, work: &Workload<'_>, cases: &[Case]) -> f64 {
    let [w, h] = EXTENT.map(|v| v as f32);
    let selection = Selection::polygon(vec![
        Point { x: 0., y: 0. },
        Point { x: w, y: 0. },
        Point { x: w, y: h },
        Point { x: 0., y: h },
    ])
    .unwrap();
    let label = work.label;
    let mut worst = 0f64;
    for (transaction, &(name, map, interpolation)) in cases.iter().enumerate() {
        let mut cpu = Vec::new();
        let mut completed = Vec::new();
        r.telemetry = telemetry::Telemetry::new(r.device(), r.queue());
        r.set_telemetry_enabled(true);
        let mut preview = layer_render::TransformPreview::single(
            transaction as u64 + 1,
            true,
            work.target,
            Some(selection.clone()),
            ImageTransform { placement: layer_core::LayerPlacement { interpolation, ..map(0.) }, ..Default::default() },
        );
        if work.native {
            let mut still = preview.clone();
            still.moving = false;
            still.targets[0].transform = ImageTransform::default();
            let start = frames(r, work, &still, 65);
            eprintln!(
                "{label} {name}: transform start {} frames, {:.3}ms in all, longest {:.3}ms",
                start.len(),
                start.iter().sum::<f64>(),
                start.iter().copied().fold(0f64, f64::max)
            );
        }
        for i in 0..FRAMES {
            preview.targets[0].transform.placement = map(i as f32 * work.step);
            let start = Instant::now();
            r.set_transform_preview(Some(&preview)).unwrap();
            submit(r, work, false);
            let submitted = start.elapsed().as_secs_f64() * 1000.;
            r.wait_idle().unwrap();
            let elapsed = start.elapsed().as_secs_f64() * 1000.;
            if i == 0 {
                eprintln!("{label} {name}: first frame {elapsed:.3}ms");
            } else if i >= WARMUP {
                cpu.push(submitted);
                completed.push(elapsed);
            }
        }
        let gpu = r
            .telemetry()
            .gpu
            .ordered()
            .into_iter()
            .map(f64::from)
            .collect();
        let (cpu, gpu, completed) = (percentiles(cpu), percentiles(gpu), percentiles(completed));
        preview.moving = false;
        let release = frames(r, work, &preview, if work.native { usize::MAX } else { 1 });
        let settled = release.iter().copied().fold(0f64, f64::max);
        eprintln!(
            "{label} {name} 6000x4000, full selection: CPU submit p50/p95/p99 {cpu:.3?}ms, GPU execution {gpu:.3?}ms, completion {completed:.3?}ms; release {} frames, longest {settled:.3}ms",
            release.len()
        );
        worst = worst.max(completed[2]).max(settled);
        r.set_transform_preview(None).unwrap();
        submit(r, work, false);
        r.wait_idle().unwrap();
    }
    worst
}

/// The drag of a lone 24-megapixel layer fitted to a 1920x1080 view.
fn fitted_drag(r: &mut WgpuRasterizer, layer: &Document, label: &str) -> f64 {
    let zoom = (1920. / EXTENT[0] as f32).min(1080. / EXTENT[1] as f32);
    let work = Workload {
        label,
        scene: layer.scene(),
        target: target(layer),
        view: ViewState { width_px: 1920, height_px: 1080, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] },
        step: 0.04,
        native: false,
    };
    submit(r, &work, true);
    r.wait_idle().unwrap();
    drag(r, &work, &CASES)
}

/// A 16-bit photo of `pixel` colors in `space`.
fn u16_source(space: RgbSpace, pixel: impl Fn(u32, u32) -> [u16; 4]) -> std::sync::Arc<SourceImage> {
    let mut builder = SourceBuilder::new(
        EXTENT,
        SourceInterpretation {
            channels: SourceChannels::Rgba,
            depth: SampleDepth::U16,
            profile: ColorProfile::Builtin(space),
            profile_assumed: false,
        },
        512 * 1024 * 1024,
    )
    .unwrap();
    for y in 0..EXTENT[1] {
        let row: Vec<_> = (0..EXTENT[0]).flat_map(|x| pixel(x, y)).flat_map(u16::to_le_bytes).collect();
        builder.push_row(&row).unwrap();
    }
    std::sync::Arc::new(builder.finish().unwrap())
}

#[test]
#[ignore = "hardware 24-megapixel paint transform benchmark; release, serial"]
fn large_paint_transform_latency() {
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let mut data = RasterData::default();
    for ty in 0..EXTENT[1].div_ceil(PAGE_SIZE) {
        for tx in 0..EXTENT[0].div_ceil(PAGE_SIZE) {
            let pixels: Vec<_> = (0..PAGE_SIZE * PAGE_SIZE)
                .flat_map(|i| {
                    let (x, y) = (
                        tx * PAGE_SIZE + i % PAGE_SIZE,
                        ty * PAGE_SIZE + i / PAGE_SIZE,
                    );
                    [(x % 200) as u8, (y % 220) as u8, ((x ^ y) % 256) as u8, 230]
                })
                .collect();
            data.tiles.insert(
                TileKey {
                    plane: RasterPlane::Color,
                    coordinate: [tx, ty],
                },
                RasterTile::backed(
                    TileBlob::encode(DocumentColor::default().paint_descriptor(), &pixels).unwrap(),
                ),
            );
        }
    }
    let mut layer = paint_document(EXTENT, "large paint transform");
    paint_mut(&mut layer).raster = RasterRevision::backed(data);
    let worst = fitted_drag(&mut r, &layer, "paint");
    assert!(worst < 8.333, "a transform drag exceeds the 120 Hz budget");
}

#[test]
#[ignore = "hardware 24-megapixel photo transform benchmark; release, serial"]
fn large_photo_transform_latency() {
    let mut layer = paint_document(EXTENT, "large photo transform");
    set_source(&mut layer, u16_source(RgbSpace::Srgb, |x, y| {
        [
            ((x * 8191 + y * 31) % 65536) as u16,
            ((x * 17 + y * 16381) % 65536) as u16,
            ((x / 173 + y / 111) % 2 * 65535) as u16,
            65535,
        ]
    }));
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let worst = fitted_drag(&mut r, &layer, "photo");
    assert!(
        worst < 8.333,
        "a photo transform drag exceeds the 120 Hz budget"
    );
}

/// The GTK photo24 workload without its adjustment layers: a 16-bit ProPhoto
/// photo in a native document, alone or with painted strokes above it and a
/// second photo below.
fn native_photo_document(layered: bool) -> layer_core::Document {
    let mut document = layer_core::Document::new(PortableId::random(), EXTENT[0], EXTENT[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
    document.artwork.compositions.get_mut(document.artwork.root).unwrap().color = layer_core::color::DocumentColor {
        space: RgbSpace::ProPhoto,
        depth: SampleDepth::U16,
    };
    set_source(&mut document, u16_source(RgbSpace::ProPhoto, |x, y| {
        [
            ((x * 55000 / EXTENT[0] + (x * 7 + y * 13) % 1024) % 65536) as u16,
            ((y * 55000 / EXTENT[1] + (x * 11 + y * 5) % 1024) % 65536) as u16,
            (((x + y) * 13 % 60000) + (x ^ y) % 1024) as u16,
            65535,
        ]
    }));
    if layered {
        let strokes_source = u16_source(RgbSpace::ProPhoto, |x, y| {
            let band = (x + 2 * y) % 900;
            let alpha = if band < 60 {
                65535
            } else if band < 80 {
                ((80 - band) * 3276) as u16
            } else {
                0
            };
            [52000, 21000, 9000, alpha]
        });
        let backdrop_source = u16_source(RgbSpace::ProPhoto, |x, y| {
            [
                (x * 11 % 50000) as u16,
                (y * 13 % 50000) as u16,
                ((x ^ y) % 40000) as u16,
                65535,
            ]
        });
        let roots = document.scene().children(None).to_vec();
        let (strokes, stroke_target) = crate::test_support::add_paint(&mut document.artwork, "strokes", EXTENT);
        let (backdrop, backdrop_target) = crate::test_support::add_paint(&mut document.artwork, "backdrop", EXTENT);
        for (target, source) in [(stroke_target, strokes_source), (backdrop_target, backdrop_source)] {
            let SourceTarget::Paint(handle) = target else { unreachable!() };
            document.artwork.paint.get_mut(handle).unwrap().base = Some(layer_core::authored::PaintBase::new((source).into()));
        }
        let root = document.composition().result;
        document.artwork.stacks.get_mut(root).unwrap().entries = vec![strokes, roots[0], backdrop, roots[1]];
        document = Document::from_artwork(document.artwork).unwrap();
    }
    document
}

#[test]
#[ignore = "hardware 24-megapixel native photo transform benchmark; release, serial"]
fn native_photo_transform_latency() {
    let [width, height] = [1600u32, 1000];
    let zoom = (width as f32 / EXTENT[0] as f32).min(height as f32 / EXTENT[1] as f32) * 0.95;
    let offset = [
        (width as f32 - EXTENT[0] as f32 * zoom) * 0.5,
        (height as f32 - EXTENT[1] as f32 * zoom) * 0.5,
    ];
    let mut worst = 0f64;
    for layered in [false, true] {
        let document = native_photo_document(layered);
        let work = Workload {
            label: if layered { "layered photo" } else { "photo" },
            scene: document.scene(),
            target: document.scene().source_target(document.scene().order()[usize::from(layered)]).unwrap(),
            view: ViewState { width_px: width, height_px: height, document_to_surface: [zoom, 0., 0., zoom, offset[0], offset[1]] },
            step: 1. / 60.,
            native: true,
        };
        let mut r = WgpuRasterizer::new_native_headless(document.composition().color).unwrap();
        submit(&mut r, &work, true);
        r.wait_idle().unwrap();
        for _ in 0..3 {
            submit(&mut r, &work, false);
            r.wait_idle().unwrap();
        }
        worst = worst.max(drag(&mut r, &work, &NATIVE_CASES));
    }
    assert!(
        worst < 8.333,
        "a native photo transform drag exceeds the 120 Hz budget"
    );
}

fn tiled_paint_data(seed: u32) -> RasterData {
    let mut data = RasterData::default();
    for ty in 0..EXTENT[1].div_ceil(PAGE_SIZE) {
        for tx in 0..EXTENT[0].div_ceil(PAGE_SIZE) {
            let pixels: Vec<_> = (0..PAGE_SIZE * PAGE_SIZE)
                .flat_map(|i| {
                    let (x, y) = (tx * PAGE_SIZE + i % PAGE_SIZE, ty * PAGE_SIZE + i / PAGE_SIZE);
                    [((x + seed * 37) % 200) as u8, ((y + seed * 53) % 220) as u8, ((x ^ y ^ seed) % 256) as u8, 220]
                })
                .collect();
            data.tiles.insert(
                TileKey { plane: RasterPlane::Color, coordinate: [tx, ty] },
                RasterTile::backed(TileBlob::encode(DocumentColor::default().paint_descriptor(), &pixels).unwrap()),
            );
        }
    }
    data
}

#[test]
#[ignore = "hardware 4-layer 24-megapixel paint transform benchmark; release, serial"]
fn four_layer_paint_transform_latency() {
    let mut doc = paint_document(EXTENT, "L0");
    let mut layers = vec![doc.scene().order()[0]];
    let mut targets = vec![target(&doc)];
    let root = doc.composition().result;
    for i in 1..4u32 {
        let (occ, t) = crate::test_support::add_paint(&mut doc.artwork, format!("L{i}"), EXTENT);
        layers.push(occ);
        targets.push(t);
    }
    doc.artwork.stacks.get_mut(root).unwrap().entries = layers;
    for (i, &t) in targets.iter().enumerate() {
        let SourceTarget::Paint(h) = t else { unreachable!() };
        doc.artwork.paint.get_mut(h).unwrap().raster = RasterRevision::backed(tiled_paint_data(i as u32));
    }
    let doc = Document::from_artwork(doc.artwork).unwrap();
    let zoom = (1920. / EXTENT[0] as f32).min(1080. / EXTENT[1] as f32);
    let view = ViewState { width_px: 1920, height_px: 1080, document_to_surface: [zoom, 0., 0., zoom, 0., 0.] };
    let work = Workload { label: "paint4", scene: doc.scene(), target: targets[0], view, step: 0.04, native: false };
    let mut r = WgpuRasterizer::new_native_headless(Default::default()).unwrap();
    let base_packet = FramePacket { view: work.view, reset_layers: false, composite_all: false, ..packet(work.scene, EXTENT) };
    crate::test_support::submit_settled(&mut r, FramePacket { reset_layers: true, composite_all: true, ..base_packet });

    let [w, h] = EXTENT.map(|v| v as f32);
    let selection = Selection::polygon(vec![
        Point { x: 0., y: 0. }, Point { x: w, y: 0. }, Point { x: w, y: h }, Point { x: 0., y: h },
    ]).unwrap();

    for (label, active_targets) in [("1-layer standby first-move", &targets[..1]), ("4-layer standby first-move", &targets[..])] {
        r.prepare_moving_pixels(active_targets.iter().map(|&t| (t, selection.clone())).collect());
        crate::test_support::submit_settled(&mut r, base_packet);
        r.wait_idle().unwrap();
        let captures_before = r.test.source_captures.get();
        let drag_preview = layer_render::TransformPreview::with_targets(
            doc.scene(),
            900 + active_targets.len() as u64,
            true,
            layer_render::TransformTarget {
                target: active_targets[0],
                selection: Some(selection.clone()),
                transform: ImageTransform {
                    placement: LayerPlacement { interpolation: Interpolation::Nearest, ..LayerPlacement::from_affine(Affine::translation(Point { x: 8., y: 4. })) },
                    ..Default::default()
                },
            },
            active_targets[1..].iter().copied(),
        ).unwrap();
        let start = Instant::now();
        r.set_transform_preview(Some(&drag_preview)).unwrap();
        crate::test_support::submit_ready(&mut r, base_packet).unwrap();
        r.wait_idle().unwrap();
        let first_move = start.elapsed().as_secs_f64() * 1000.;
        let extra_captures = r.test.source_captures.get() - captures_before;
        eprintln!("{label}: first-move {first_move:.3}ms (extra source captures: {extra_captures})");
        r.set_transform_preview(None).unwrap();
        r.prepare_moving_pixels(Vec::new());
        crate::test_support::submit_settled(&mut r, base_packet);
        r.wait_idle().unwrap();
    }

    let cases: [Case; 4] = [CASES[0], CASES[3], CASES[4], CASES[7]];
    for (tx, &(name, map, interpolation)) in cases.iter().enumerate() {
        let mut cpu = Vec::new();
        let mut completed = Vec::new();
        r.telemetry = telemetry::Telemetry::new(r.device(), r.queue());
        r.set_telemetry_enabled(true);
        let make = |moving: bool, placement: LayerPlacement| {
            layer_render::TransformPreview::with_targets(
                doc.scene(),
                tx as u64 + 1,
                moving,
                layer_render::TransformTarget {
                    target: targets[0],
                    selection: Some(selection.clone()),
                    transform: ImageTransform { placement: LayerPlacement { interpolation, ..placement }, ..Default::default() },
                },
                targets[1..].iter().copied(),
            ).unwrap()
        };
        for i in 0..FRAMES {
            let preview = make(true, map(i as f32 * work.step));
            let start = Instant::now();
            r.set_transform_preview(Some(&preview)).unwrap();
            submit(&mut r, &work, false);
            let submitted = start.elapsed().as_secs_f64() * 1000.;
            r.wait_idle().unwrap();
            let elapsed = start.elapsed().as_secs_f64() * 1000.;
            if i == 0 {
                eprintln!("paint4 {name}: first frame {elapsed:.3}ms");
            } else if i >= WARMUP {
                cpu.push(submitted);
                completed.push(elapsed);
            }
        }
        let gpu: Vec<_> = r.telemetry().gpu.ordered().into_iter().map(f64::from).collect();
        let (cpu, gpu, completed) = (percentiles(cpu), percentiles(gpu), percentiles(completed));
        let release = frames(&mut r, &work, &make(false, map((FRAMES - 1) as f32 * work.step)), 1);
        let settled = release.iter().copied().fold(0f64, f64::max);
        eprintln!("paint4 {name} 6000x4000 x4: CPU submit p50/p95/p99 {cpu:.3?}ms, GPU execution {gpu:.3?}ms, completion {completed:.3?}ms; release {} frames, longest {settled:.3}ms", release.len());
        r.set_transform_preview(None).unwrap();
        submit(&mut r, &work, false);
        r.wait_idle().unwrap();
    }
}
