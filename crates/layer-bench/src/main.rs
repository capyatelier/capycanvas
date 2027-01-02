use layer_core::color::{DocumentColor, RgbSpace, SampleDepth};
use layer_core::{
    BrushStabilization, DefaultBrushPreset as Preset, Document, Edit, Occurrence, OccurrenceContent, OccurrenceHandle, PaintSource, PortableId, RecordChange, Point,
    StrokeTool, default_brush,
};
use layer_engine::{
    CanvasEngine, InputProducer, InstantFeedbackConfig, PenEvent, PenPhase, SampleFlags, ToolKind,
    ViewTransform, input_queue,
};
use layer_render::ViewState;
use layer_render_wgpu::{GpuRasterMetrics, WgpuRasterizer};
use std::error::Error;
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod blend_study;
mod previews;
mod replay;

const WIDTH: u32 = 4096;
const HEIGHT: u32 = 4096;
const EVENTS_PER_FRAME: usize = 8;
const FRAME_BUDGET_MICROS: u64 = 8_333;

// One explicit mode for every canvas in this process, including warm-up and
// report probes. Initialized once before GPU work.
static DOCUMENT_COLOR: std::sync::OnceLock<DocumentColor> = std::sync::OnceLock::new();
static DOCUMENT_BLENDING: std::sync::OnceLock<layer_core::BlendSpace> = std::sync::OnceLock::new();

fn document_blending() -> layer_core::BlendSpace {
    DOCUMENT_BLENDING.get().copied().unwrap_or_default()
}

fn document_mode() -> String {
    let color = document_color();
    format!("{} integer{}, {} blending; native integer backing, Float32 working tiles",
        color.space.name(), color.depth.bits(), document_blending().label())
}

fn document_color() -> DocumentColor {
    DOCUMENT_COLOR.get().copied().unwrap_or_default()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Group { Legacy, Painter, Sculpt }
#[derive(Clone, Copy, Debug)]
enum StrokePath {
    Bezier(usize, [(f32, f32); 4]),
    Lissajous(usize, f32, f32, f32, f32),
}
impl StrokePath {
    fn samples(self) -> Vec<Sample> {
        match self {
            Self::Bezier(n, control) => bezier(n, control),
            Self::Lissajous(n, rx, ry, px, py) => lissajous(n, rx, ry, px, py),
        }
    }
}
#[derive(Debug)]
struct Stroke(Brush, StrokePath);
#[derive(Debug)]
enum Workload {
    Strokes(&'static [Stroke]),
    LiquifyMulti(usize, &'static [Stroke]),
    Pencil,
    Layers,
    Painter(Preset, f32, f32),
}
#[derive(Debug)]
struct Scenario {
    name: &'static str,
    features: &'static str,
    group: Group,
    base: &'static [Stroke],
    workload: Workload,
}
const EMPTY: &[Stroke] = &[];
const DESTINATION: &[Stroke] = &[
    Stroke(brush(Preset::Paintbrush, 760.0, 0.92, [0.62, 0.025, 0.008, 1.0]), StrokePath::Lissajous(260, 1360.0, 1100.0, 0.0, 0.4)),
    Stroke(brush(Preset::Airbrush, 620.0, 0.72, [0.015, 0.18, 0.68, 1.0]), StrokePath::Bezier(260, [(320.0, 3280.0), (1260.0, 440.0), (2840.0, 3720.0), (3760.0, 720.0)])),
    Stroke(brush(Preset::Chalk, 130.0, 0.8, [0.82, 0.42, 0.015, 1.0]), StrokePath::Lissajous(300, 1160.0, 880.0, 1.1, 0.0)),
];
const PAINTER_BASE: &[Stroke] = &[
    Stroke(brush(Preset::Marker, 620.0, 0.86, [0.48, 0.025, 0.010, 1.0]), StrokePath::Bezier(120, [(520.0, 1200.0), (1180.0, 820.0), (1740.0, 1360.0), (2180.0, 1080.0)])),
    Stroke(brush(Preset::Marker, 660.0, 0.82, [0.012, 0.055, 0.42, 1.0]), StrokePath::Bezier(120, [(1600.0, 2860.0), (2250.0, 2500.0), (2880.0, 3160.0), (3520.0, 2700.0)])),
    Stroke(brush(Preset::Marker, 440.0, 0.76, [0.64, 0.24, 0.008, 1.0]), StrokePath::Bezier(100, [(760.0, 3320.0), (1460.0, 2540.0), (2760.0, 1660.0), (3420.0, 760.0)])),
];
const ERASER_BASE: &[Stroke] = &[
    Stroke(brush(Preset::Paintbrush, 720.0, 0.9, [0.18, 0.035, 0.012, 1.0]), StrokePath::Lissajous(700, 1500.0, 1320.0, 0.4, 1.1)),
];
const GPEN: &[Stroke] = &[
    Stroke(brush(Preset::GPen, 24.0, 1.0, [0.004, 0.006, 0.009, 1.0]), StrokePath::Lissajous(1400, 1780.0, 1360.0, 0.0, 0.3)),
    Stroke(brush(Preset::GPen, 13.0, 0.92, [0.025, 0.01, 0.008, 1.0]), StrokePath::Bezier(900, [(340.0, 3280.0), (1160.0, 420.0), (2820.0, 3740.0), (3760.0, 680.0)])),
];
const ERASER: &[Stroke] = &[
    Stroke(brush(Preset::Eraser, 360.0, 0.85, [0.0, 0.0, 0.0, 1.0]), StrokePath::Bezier(600, [(280.0, 700.0), (1260.0, 3680.0), (2740.0, 300.0), (3810.0, 3400.0)])),
    Stroke(brush(Preset::Eraser, 620.0, 0.5, [0.0, 0.0, 0.0, 1.0]), StrokePath::Lissajous(520, 1300.0, 1000.0, 1.2, 0.2)),
];
const PAINTBRUSH: &[Stroke] = &[
    Stroke(brush(Preset::Paintbrush, 680.0, 0.82, [0.28, 0.025, 0.008, 1.0]), StrokePath::Bezier(560, [(220.0, 700.0), (1400.0, 3600.0), (2400.0, 300.0), (3880.0, 3150.0)])),
    Stroke(brush(Preset::Paintbrush, 520.0, 0.72, [0.01, 0.06, 0.24, 1.0]), StrokePath::Bezier(520, [(300.0, 3300.0), (1300.0, 500.0), (2880.0, 3900.0), (3780.0, 760.0)])),
    Stroke(brush(Preset::Paintbrush, 880.0, 0.5, [0.5, 0.2, 0.006, 1.0]), StrokePath::Lissajous(500, 1250.0, 980.0, 0.2, 1.8)),
];
const AIRBRUSH: &[Stroke] = &[
    Stroke(brush(Preset::Airbrush, 420.0, 0.82, [0.025, 0.12, 0.56, 1.0]), StrokePath::Lissajous(520, 1460.0, 1180.0, 0.2, 0.8)),
];
const CHALK: &[Stroke] = &[
    Stroke(brush(Preset::Chalk, 150.0, 0.9, [0.68, 0.08, 0.025, 1.0]), StrokePath::Bezier(480, [(260.0, 700.0), (1180.0, 3600.0), (2800.0, 280.0), (3820.0, 3340.0)])),
    Stroke(brush(Preset::Chalk, 96.0, 0.72, [0.03, 0.18, 0.52, 1.0]), StrokePath::Lissajous(420, 1320.0, 1040.0, 1.1, 0.0)),
];
const MARKER: &[Stroke] = &[
    Stroke(brush(Preset::Marker, 230.0, 0.78, [0.78, 0.035, 0.12, 0.78]), StrokePath::Lissajous(480, 1520.0, 1120.0, 0.0, 1.2)),
];
const SPRAY: &[Stroke] = &[
    Stroke(brush(Preset::Spray, 42.0, 0.74, [0.025, 0.42, 0.09, 1.0]), StrokePath::Lissajous(420, 1420.0, 1080.0, 0.9, 0.3)),
];
const DUAL_TEXTURE: &[Stroke] = &[
    Stroke(brush(Preset::DualTexture, 340.0, 0.88, [0.09, 0.018, 0.48, 1.0]), StrokePath::Bezier(480, [(240.0, 3180.0), (1260.0, 320.0), (2860.0, 3820.0), (3850.0, 760.0)])),
];
const MULTIPLY_GLAZE: &[Stroke] = &[
    Stroke(brush(Preset::MultiplyGlaze, 320.0, 0.66, [0.06, 0.22, 0.76, 1.0]), StrokePath::Lissajous(360, 1280.0, 940.0, 0.6, 1.4)),
];
const SMUDGE: &[Stroke] = &[
    Stroke(brush(Preset::Smudge, 260.0, 0.94, [0.0, 0.0, 0.0, 1.0]), StrokePath::Bezier(360, [(420.0, 860.0), (1250.0, 3500.0), (2870.0, 420.0), (3680.0, 3210.0)])),
];
const WET_ROUND: &[Stroke] = &[
    Stroke(brush(Preset::WetRound, 300.0, 0.86, [0.015, 0.12, 0.62, 1.0]), StrokePath::Lissajous(360, 1260.0, 920.0, 0.3, 1.0)),
];
const LIQUIFY_PUSH: &[Stroke] = &[
    Stroke(brush(Preset::LiquifyPush, 520.0, 1.0, [0.0; 4]), StrokePath::Bezier(300, [(520.0, 1120.0), (1480.0, 3280.0), (2720.0, 620.0), (3560.0, 3020.0)])),
];
const LIQUIFY_TWIRL: &[Stroke] = &[
    Stroke(brush(Preset::LiquifyTwirl, 720.0, 1.0, [0.0; 4]), StrokePath::Lissajous(240, 980.0, 760.0, 0.2, 0.5)),
];
const LIQUIFY_PINCH: &[Stroke] = &[
    Stroke(brush(Preset::LiquifyPinch, 720.0, 1.0, [0.0; 4]), StrokePath::Lissajous(240, 980.0, 760.0, 0.2, 0.5)),
];
const LIQUIFY_EXPAND: &[Stroke] = &[
    Stroke(brush(Preset::LiquifyExpand, 720.0, 1.0, [0.0; 4]), StrokePath::Lissajous(240, 980.0, 760.0, 0.2, 0.5)),
];
const LIQUIFY_CRYSTALS: &[Stroke] = &[
    Stroke(brush(Preset::LiquifyCrystals, 720.0, 1.0, [0.0; 4]), StrokePath::Lissajous(240, 980.0, 760.0, 0.2, 0.5)),
];
const DITHER: &[Stroke] = &[
    Stroke(brush(Preset::DitherBlender, 512.0, 1.0, [0.0; 4]), StrokePath::Bezier(320, [(260.0, 820.0), (1180.0, 3500.0), (2760.0, 320.0), (3840.0, 3080.0)])),
    Stroke(brush(Preset::DitherBlender, 512.0, 1.0, [0.0; 4]), StrokePath::Bezier(300, [(320.0, 3220.0), (1320.0, 420.0), (2920.0, 3780.0), (3760.0, 860.0)])),
    Stroke(brush(Preset::DitherBlender, 512.0, 1.0, [0.0; 4]), StrokePath::Lissajous(280, 1180.0, 860.0, 0.45, 1.2)),
];
const PAINTER_PATTERNS: &[(f32, f32, [f32; 4], StrokePath)] = &[
    (1.0, 1.0, [0.72, 0.018, 0.008, 1.0], StrokePath::Bezier(320, [(260.0, 820.0), (1180.0, 3500.0), (2760.0, 320.0), (3840.0, 3080.0)])),
    (0.78, 0.90, [0.006, 0.032, 0.46, 1.0], StrokePath::Bezier(300, [(320.0, 3220.0), (1320.0, 420.0), (2920.0, 3780.0), (3760.0, 860.0)])),
    (0.58, 0.82, [0.88, 0.30, 0.006, 1.0], StrokePath::Lissajous(280, 1180.0, 860.0, 0.45, 1.2)),
    (0.44, 0.76, [0.004, 0.34, 0.18, 1.0], StrokePath::Lissajous(260, 1420.0, 620.0, 1.1, 0.2)),
];
const SCENARIOS: &[Scenario] = &[
    Scenario { name: "gpen_inking", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Strokes(GPEN) },
    Scenario { name: "pencil_shading", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Pencil },
    Scenario { name: "large_eraser", features: "existing path",
        group: Group::Legacy, base: ERASER_BASE, workload: Workload::Strokes(ERASER) },
    Scenario { name: "large_paintbrush", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Strokes(PAINTBRUSH) },
    Scenario { name: "soft_airbrush", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Strokes(AIRBRUSH) },
    Scenario { name: "anchored_grain_chalk", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Strokes(CHALK) },
    Scenario { name: "flat_marker", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Strokes(MARKER) },
    Scenario { name: "scatter_spray", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Strokes(SPRAY) },
    Scenario { name: "dual_texture", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Strokes(DUAL_TEXTURE) },
    Scenario { name: "multiply_glaze", features: "existing path",
        group: Group::Legacy, base: DESTINATION, workload: Workload::Strokes(MULTIPLY_GLAZE) },
    Scenario { name: "smudge_pickup", features: "smudge advection",
        group: Group::Legacy, base: DESTINATION, workload: Workload::Strokes(SMUDGE) },
    Scenario { name: "wet_round_oklab", features: "mixing stamp",
        group: Group::Legacy, base: DESTINATION, workload: Workload::Strokes(WET_ROUND) },
    Scenario { name: "liquify_push", features: "bilinear deformation",
        group: Group::Legacy, base: DESTINATION, workload: Workload::Strokes(LIQUIFY_PUSH) },
    Scenario { name: "liquify_twirl", features: "bilinear deformation",
        group: Group::Legacy, base: DESTINATION, workload: Workload::Strokes(LIQUIFY_TWIRL) },
    Scenario { name: "layered_composite", features: "existing path",
        group: Group::Legacy, base: EMPTY, workload: Workload::Layers },
    Scenario { name: "dither_blender", features: "512 px source-color redistribution",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Strokes(DITHER) },
    Scenario { name: "textured_flat_filbert", features: "advanced dry",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::TexturedFlat, 420.0, 0.88) },
    Scenario { name: "dry_scumble", features: "coverage",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::DryScumble, 520.0, 0.82) },
    Scenario { name: "pastel_block", features: "advanced dry",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::PastelBlock, 340.0, 0.84) },
    Scenario { name: "transparent_glaze", features: "coverage",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::TransparentGlaze, 620.0, 0.72) },
    Scenario { name: "opaque_gouache", features: "mixing stamp",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::OpaqueGouache, 480.0, 0.92) },
    Scenario { name: "watercolor_wash_edge", features: "simulated wash + paced layer writes",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::WatercolorWash, 700.0, 0.78) },
    Scenario { name: "wet_watercolor", features: "simulated wash + paced layer writes",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::WetWatercolor, 620.0, 0.82) },
    Scenario { name: "loaded_oil_mixer", features: "mixing stamp",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::LoadedOil, 560.0, 0.94) },
    Scenario { name: "palette_knife", features: "mixing stamp",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::PaletteKnife, 680.0, 0.90) },
    Scenario { name: "natural_blender", features: "smudge advection",
        group: Group::Painter, base: PAINTER_BASE, workload: Workload::Painter(Preset::NaturalBlender, 520.0, 0.88) },
    Scenario { name: "liquify_pinch", features: "bilinear deformation",
        group: Group::Sculpt, base: DESTINATION, workload: Workload::Strokes(LIQUIFY_PINCH) },
    Scenario { name: "liquify_expand", features: "bilinear deformation",
        group: Group::Sculpt, base: DESTINATION, workload: Workload::Strokes(LIQUIFY_EXPAND) },
    Scenario { name: "liquify_crystals", features: "bilinear deformation",
        group: Group::Sculpt, base: DESTINATION, workload: Workload::Strokes(LIQUIFY_CRYSTALS) },
    Scenario { name: "liquify_push_4", features: "4-layer bilinear deformation",
        group: Group::Sculpt, base: DESTINATION, workload: Workload::LiquifyMulti(4, LIQUIFY_PUSH) },
];
impl Scenario {
    fn select(group: Option<Group>) -> Vec<&'static Self> {
        SCENARIOS.iter().filter(|s| group.is_none_or(|g| g == s.group)).collect()
    }
    fn parse(value: &str) -> Option<&'static Self> { SCENARIOS.iter().find(|s| s.name == value) }
}

#[derive(Debug)]
struct Options {
    color: DocumentColor,
    blending: layer_core::BlendSpace,
    scenarios: Vec<&'static Scenario>,
    output_dir: PathBuf,
    report_path: PathBuf,
    repeats: usize,
}

#[derive(Clone, Copy)]
struct Sample {
    x: f32,
    y: f32,
    pressure: f32,
}

#[derive(Clone, Copy, Debug)]
struct Brush {
    preset: Preset,
    diameter: f32,
    opacity: f32,
    color: [f32; 4],
}

struct StrokeSpec {
    layer: OccurrenceHandle,
    brush: Brush,
    samples: Vec<Sample>,
}

#[derive(Clone, Copy)]
struct FrameMeasurement {
    backing_reserved_bytes: u64,
    submit_micros: u64,
    completed_micros: u64,
    commit: bool,
}

struct BenchResult {
    samples: Vec<FrameMeasurement>,
    backing_reserved_bytes: u64,
    name: &'static str,
    repeats: usize,
    frames: usize,
    p50_micros: u64,
    p95_micros: u64,
    p99_micros: u64,
    max_micros: u64,
    submit_p95_micros: u64,
    submit_p50_micros: u64,
    submit_p99_micros: u64,
    commit_submit_p99_micros: u64,
    over_budget: usize,
    commit_over_budget: usize,
    dabs: u64,
    candidate_pixels: u64,
    composited_pixels: u64,
    paint_pages: u64,
    preview_pages: u64,
    coverage_pages: u64,
    material_pages: u64,
    storage_bytes: u64,
    commit_p99_micros: u64,
}

struct Canvas {
    producer: InputProducer<PenEvent>,
    primary: OccurrenceHandle,
    engine: Box<CanvasEngine<WgpuRasterizer>>,
    sequence: u64,
    real_timestamp_ns: u64,
    submitted_events: u64,
    clock_ns: Option<u64>,
}

impl Canvas {
    fn new() -> Result<Self, String> {
        Self::configured([WIDTH, HEIGHT], [0.93, 0.92, 0.88, 1.0])
    }

    fn configured(extent: [u32; 2], backdrop: [f32; 4]) -> Result<Self, String> {
        Self::prepared(extent, backdrop, |_| {})
    }

    fn prepared(extent: [u32; 2], backdrop: [f32; 4], prepare: impl FnOnce(&mut Document)) -> Result<Self, String> {
        let color = document_color();
        let mut document = Document::new(PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() });
        let composition = document.artwork.compositions.get_mut(document.artwork.root).unwrap();
        composition.color = color;
        composition.blend = document_blending();
        let scene = document.scene();
        let backdrop_handle = *scene.constant_backdrop().first().unwrap();
        let effect = scene.effect(backdrop_handle).unwrap();
        let key = effect.program.constant_color.as_deref().unwrap();
        let color_index = effect.program.parameters.iter().position(|parameter| parameter.key.as_ref() == key).unwrap();
        let effect_handle = match scene.occurrence(backdrop_handle).unwrap().content {
            OccurrenceContent::Effect(handle) => handle,
            _ => unreachable!(),
        };
        document.artwork.effects.get_mut(effect_handle).unwrap().values[color_index] =
            layer_core::EffectValue::Color(layer_core::color::RgbColor::from_linear(color.space, backdrop).unwrap());
        prepare(&mut document);
        let view = ViewState {
            width_px: extent[0],
            height_px: extent[1],
            document_to_surface: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        Self::opened(document, view, ViewTransform::IDENTITY)
    }

    fn opened(document: Document, view: ViewState, transform: ViewTransform) -> Result<Self, String> {
        let primary = document.working.occurrence.ok_or("the drawing has no working layer")?;
        let (producer, consumer) = input_queue(16_384);
        let backend = WgpuRasterizer::new_native_headless(document.composition().color).map_err(|e| e.to_string())?;
        let mut engine =
            CanvasEngine::new(backend, document, consumer, view, transform)
                .map_err(|e| e.to_string())?;
        engine
            .set_instant_feedback(InstantFeedbackConfig {
                enabled: false,
                ..InstantFeedbackConfig::default()
            })
            .map_err(|e| e.to_string())?;
        let mut canvas = Self {
            producer,
            primary,
            engine: Box::new(engine),
            sequence: 0,
            real_timestamp_ns: 0,
            submitted_events: 0,
            clock_ns: None,
        };
        canvas.draw()?;
        canvas.wait_idle()?;
        Ok(canvas)
    }

    fn draw(&mut self) -> Result<(), String> {
        match self.clock_ns {
            Some(at) => self.engine.render_frame_at(at),
            None => self.engine.render_frame(),
        }.map_err(|e| e.to_string())
    }

    // Backpressure can defer consumption. Never record an empty submission as
    // a completed drawing frame. Count actual CPU frame creation separately
    // from time spent awaiting bounded backing capacity.
    fn drain_submitted(&mut self) -> Result<u64, String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut cpu = 0;
        while self.engine.metrics().input_events < self.submitted_events {
            if Instant::now() >= deadline {
                return Err("Input did not drain within the capture deadline".into());
            }
            self.wait_idle()?;
            std::thread::yield_now();
            let start = Instant::now();
            self.draw()?;
            cpu += start.elapsed().as_micros() as u64;
        }
        Ok(cpu)
    }

    fn wait_idle(&mut self) -> Result<(), String> {
        self.engine
            .backend_mut()
            .wait_idle()
            .map_err(|e| e.to_string())
    }

    fn undo(&mut self) -> Result<(), String> {
        self.settle()?;
        if !self.engine.undo().map_err(|e| e.to_string())? {
            return Err("warm-up stroke was not committed".to_owned());
        }
        // A capture queue can defer the undo submission. Finish the actual
        // restoration here, outside the drawing measurement window.
        let frames = self.engine.metrics().frames;
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.engine.metrics().frames == frames {
            if Instant::now() >= deadline {
                return Err("Warm-up undo did not finish".into());
            }
            self.draw()?;
            self.wait_idle()?;
            std::thread::yield_now();
        }
        self.wait_idle()
    }

    fn set_brush(&mut self, brush: Brush) -> Result<(), String> {
        let mut snapshot = default_brush(brush.preset);
        snapshot.diameter = brush.diameter;
        snapshot.opacity = brush.opacity;
        snapshot.color_rgba_linear = brush.color;
        snapshot.stabilization = BrushStabilization {
            strength: 0.0,
            pressure_smoothing: 0.0,
            ..snapshot.stabilization
        };
        self.engine.set_brush(snapshot).map_err(|e| e.to_string())?;
        self.engine.set_tool(if matches!(brush.preset, Preset::Eraser | Preset::BlockEraser | Preset::HardEraser | Preset::SoftEraser
            | Preset::KneadedEraser | Preset::Chamois | Preset::Scrape | Preset::TornPaper | Preset::PaperTowel) {
            StrokeTool::Eraser
        } else {
            StrokeTool::Brush
        });
        Ok(())
    }

    fn set_active_layer(&mut self, layer: OccurrenceHandle) -> Result<(), String> {
        if self.engine.document().working.occurrence == Some(layer)
            && self.engine.document().working.layer_selection.len() <= 1
        {
            return Ok(());
        }
        self.settle()?;
        self.engine
            .set_active_layer(layer)
            .map_err(|e| e.to_string())
    }

    fn set_layer_selection(&mut self, layers: &[OccurrenceHandle]) -> Result<(), String> {
        self.settle()?;
        let mut working = self.engine.document().working.clone();
        working.occurrence = Some(layers[0]);
        working.target = self.engine.document().scene().source_target(layers[0]);
        working.layer_selection = layers.iter().copied().collect();
        self.engine.apply_edit(Edit::Working(working)).map_err(|e| e.to_string())
    }

    fn add_layer(&mut self, name: &str, index: usize) -> Result<OccurrenceHandle, String> {
        self.settle()?;
        let document=self.engine.document();
        let paint=RecordChange::insert(&document.artwork.paint,PaintSource {domain:document.composition().size,raster:Default::default(),base:None,operations:Default::default()});
        let occurrence=RecordChange::insert(&document.artwork.occurrences,Occurrence::new(OccurrenceContent::Paint(paint.handle),name));
        let id=occurrence.handle;
        let stack=document.composition().result;
        let mut value=document.artwork.stacks.get(stack).unwrap().clone();
        value.entries.insert(index,id);
        let membership=RecordChange::replace(&document.artwork.stacks,stack,Some(value)).map_err(str::to_string)?;
        self.engine.apply_edit(Edit::Batch(vec![Edit::Paint(paint),Edit::Occurrence(occurrence),Edit::Stack(membership)])).map_err(|e|e.to_string())?;
        Ok(id)
    }

    fn set_layer_opacity(&mut self, layer: OccurrenceHandle, opacity: f32) -> Result<(), String> {
        self.engine
            .set_layer_opacity(layer, opacity)
            .map_err(|e| e.to_string())
    }

    fn submit(&mut self, events: &[PenEvent]) -> Result<(), String> {
        for (accepted, event) in events.iter().enumerate() {
            if self.producer.push(*event).is_err() {
                return Err(format!(
                    "event ingress accepted {accepted} of {} records",
                    events.len()
                ));
            }
        }
        self.submitted_events += events.len() as u64;
        Ok(())
    }

    fn raster_metrics(&self) -> GpuRasterMetrics {
        self.engine.backend().metrics()
    }

    fn write_png(&mut self, path: &Path) -> Result<(), Box<dyn Error>> {
        let ([width, height], rgba) = self.settled_rgba()?;
        let file = BufWriter::new(File::create(path)?);
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgba)?;
        Ok(())
    }

    fn settle(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.engine.has_pending_input() || self.engine.has_pending_document_edits() {
            if Instant::now() >= deadline {
                return Err("Canvas work did not finish before edit".into());
            }
            self.draw()?;
            if self.engine.has_pending_input() || self.engine.has_pending_document_edits() {
                self.wait_idle()?;
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        Ok(())
    }

    fn settled_rgba(&mut self) -> Result<([u32; 2], Vec<u8>), Box<dyn Error>> {
        self.settle()?;
        let extent = self.engine.backend().document_extent();
        let rgba = self.engine
            .backend_mut()
            .readback_srgb_rgba8()
            .map_err(|e| e.to_string())?;
        Ok((extent, rgba))
    }

    fn next_event(&mut self, sample: Sample, phase: PenPhase) -> PenEvent {
        self.real_timestamp_ns = self.real_timestamp_ns.saturating_add(1_000_000);
        self.sequence = self.sequence.saturating_add(1);
        PenEvent {
            device_id: 1,
            sequence: self.sequence,
            timestamp_ns: self.real_timestamp_ns,
            view_revision: 0,
            surface_position: Point {
                x: sample.x,
                y: sample.y,
            },
            pressure: sample.pressure,
            tilt_radians: [0.0, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: ToolKind::Pen,
            flags: SampleFlags::PRIMARY,
        }
    }
}

fn phase(index: usize, count: usize) -> PenPhase {
    if index == 0 {
        PenPhase::Down
    } else if index + 1 == count {
        PenPhase::Up
    } else {
        PenPhase::Move
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    if std::env::args().nth(1).as_deref() == Some("--blend-study") {
        let directory = std::env::args().nth(2).ok_or("--blend-study needs an output directory")?;
        return blend_study::run(Path::new(&directory), &blend_study::catalog());
    }
    if std::env::args().nth(1).as_deref() == Some("--replay") {
        let (Some(scene), Some(directory)) = (std::env::args().nth(2), std::env::args().nth(3)) else {
            return Err("--replay needs a scene file and an output directory".into());
        };
        return replay::run(Path::new(&scene), Path::new(&directory));
    }
    if std::env::args().nth(1).as_deref() == Some("--brush-previews") {
        let directory = std::env::args().nth(2).unwrap_or_else(|| "assets/brush-previews".into());
        return previews::generate(Path::new(&directory));
    }
    let options = parse_options()?;
    DOCUMENT_COLOR.set(options.color).expect("benchmark color initialized once");
    DOCUMENT_BLENDING.set(options.blending).expect("benchmark blending initialized once");
    eprintln!("Document mode: {}", document_mode());
    fs::create_dir_all(&options.output_dir)?;
    if let Some(parent) = options.report_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let mut results = Vec::with_capacity(options.scenarios.len());
    for scenario in &options.scenarios {
        eprintln!("measuring {} at {}x{}", scenario.name, WIDTH, HEIGHT);
        let (result, mut canvas) = measure_scenario(scenario, options.repeats)?;
        let image_path = options.output_dir.join(format!("{}.png", scenario.name));
        canvas.write_png(&image_path)?;
        print_result(&result);
        results.push(result);
    }
    write_report(&options.report_path, &results)?;
    write_frame_samples(&options.report_path.with_extension("frames.csv"), &results)?;
    write_gallery(&options.output_dir, &results)?;

    Ok(())
}

fn parse_options() -> Result<Options, Box<dyn Error>> {
    let mut color = DocumentColor::default();
    let mut blending = layer_core::BlendSpace::Linear;
    let mut scenarios = Scenario::select(Some(Group::Legacy));
    let mut output_dir = PathBuf::from("artifacts/images");
    let mut report_path = PathBuf::from("artifacts/benchmarks/gpu-4k.md");
    let mut repeats = 1;
    let mut arguments = std::env::args().skip(1);
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--space" => {
                color.space = match arguments.next().ok_or("--space needs a value")?.as_str() {
                    "srgb" => RgbSpace::Srgb,
                    "p3" => RgbSpace::DisplayP3,
                    "adobe-rgb" => RgbSpace::AdobeRgb,
                    "prophoto" => RgbSpace::ProPhoto,
                    _ => return Err("--space needs srgb, p3, adobe-rgb, or prophoto".into()),
                };
            }
            "--blending" => {
                blending = match arguments.next().ok_or("--blending needs a value")?.as_str() {
                    "linear" => layer_core::BlendSpace::Linear,
                    "perceptual" => layer_core::BlendSpace::Perceptual,
                    _ => return Err("--blending needs linear or perceptual".into()),
                };
            }
            "--depth" => {
                color.depth = match arguments.next().ok_or("--depth needs a value")?.parse::<u32>()? {
                    8 => SampleDepth::U8, 16 => SampleDepth::U16,
                    _ => return Err("--depth needs 8 or 16".into()),
                };
            }
            "--scenario" => {
                let value = arguments.next().ok_or("--scenario needs a value")?;
                scenarios = if value == "all" {
                    Scenario::select(None)
                } else if value == "legacy" {
                    Scenario::select(Some(Group::Legacy))
                } else if value == "painter" {
                    Scenario::select(Some(Group::Painter))
                } else if value == "sculpt" {
                    Scenario::select(Some(Group::Sculpt))
                } else if value == "dry" {
                    Scenario::select(Some(Group::Legacy)).into_iter().take(9).collect()
                } else if value == "watercolor" {
                    vec![Scenario::parse("watercolor_wash_edge").unwrap(), Scenario::parse("wet_watercolor").unwrap()]
                } else {
                    vec![Scenario::parse(&value).ok_or("unknown scenario")?]
                };
            }
            "--output-dir" => {
                output_dir = PathBuf::from(arguments.next().ok_or("--output-dir needs a value")?);
            }
            "--report" => {
                report_path = PathBuf::from(arguments.next().ok_or("--report needs a value")?);
            }
            "--repeats" => {
                repeats = arguments
                    .next()
                    .ok_or("--repeats needs a value")?
                    .parse::<usize>()?;
                if repeats == 0 {
                    return Err("--repeats must be at least 1".into());
                }
            }
            "--help" | "-h" => {
                println!(
                    "gpu-bench [--scenario all|legacy|painter|dry|watercolor|SCENARIO_NAME] \
                     [--output-dir PATH] [--report PATH] [--repeats N] \
                     [--space srgb|p3|adobe-rgb|prophoto] [--depth 8|16] [--blending linear|perceptual]"
                );
                std::process::exit(0);
            }
            _ => return Err(format!("unknown argument: {argument}").into()),
        }
    }
    Ok(Options {
        color,
        blending,
        scenarios,
        output_dir,
        report_path,
        repeats,
    })
}

fn measure_scenario(
    kind: &Scenario,
    repeats: usize,
) -> Result<(BenchResult, Canvas), Box<dyn Error>> {
    let mut all_measurements = Vec::new();
    let mut aggregate_metrics = GpuRasterMetrics::default();
    let mut storage_bytes = 0;
    let mut final_canvas = None;
    for repeat in 0..repeats {
        eprintln!("  repetition {}/{}", repeat + 1, repeats);
        let mut canvas = Canvas::new()?;
        for index in 0..31 {
            let _ = canvas.add_layer(&format!("Empty benchmark layer {index}"), 1)?;
        }
        canvas.draw()?;
        canvas.wait_idle()?;
        let strokes = prepare_scenario(kind, &mut canvas)?;
        if !strokes.is_empty() {
            run_strokes(&mut canvas, &strokes, None)?;
            for _ in &strokes { canvas.undo()?; }
        }
        let before = canvas.raster_metrics();
        let mut measurements = Vec::with_capacity(
            strokes
                .iter()
                .map(|stroke| stroke.samples.len().div_ceil(EVENTS_PER_FRAME))
                .sum(),
        );
        run_strokes(&mut canvas, &strokes, Some(&mut measurements))?;
        let after = canvas.raster_metrics();
        merge_metrics_delta(&mut aggregate_metrics, &before, &after);
        storage_bytes = layer_render::CanvasRenderer::telemetry(canvas.engine.backend()).resident_bytes.max(storage_bytes);
        all_measurements.extend(measurements);
        // Retain only the final repetition for the gallery export. Keeping the
        // previous full 4K canvas alive while allocating the next one needlessly
        // doubles benchmark VRAM without changing any measured work.
        if repeat + 1 == repeats {
            final_canvas = Some(canvas);
        }
    }
    Ok((
        summarize(kind, repeats, &all_measurements, &aggregate_metrics, storage_bytes),
        final_canvas.expect("repeats is validated as non-zero"),
    ))
}

fn merge_metrics_delta(
    aggregate: &mut GpuRasterMetrics,
    before: &GpuRasterMetrics,
    after: &GpuRasterMetrics,
) {
    aggregate.dabs = aggregate
        .dabs
        .saturating_add(after.dabs.saturating_sub(before.dabs));
    aggregate.raster_candidate_pixels = aggregate.raster_candidate_pixels.saturating_add(
        after
            .raster_candidate_pixels
            .saturating_sub(before.raster_candidate_pixels),
    );
    aggregate.composited_pixels = aggregate.composited_pixels.saturating_add(
        after
            .composited_pixels
            .saturating_sub(before.composited_pixels),
    );
    aggregate.paint_pages = aggregate.paint_pages.max(after.paint_pages);
    aggregate.preview_pages = aggregate.preview_pages.max(after.preview_pages);
    aggregate.coverage_pages = aggregate.coverage_pages.max(after.coverage_pages);
    aggregate.material_pages = aggregate.material_pages.max(after.material_pages);
}

fn specs(strokes: &[Stroke], layer: OccurrenceHandle) -> Vec<StrokeSpec> {
    strokes.iter().map(|Stroke(brush, path)| StrokeSpec { layer, brush: *brush, samples: path.samples() }).collect()
}
fn prepare_scenario(kind: &Scenario, canvas: &mut Canvas) -> Result<Vec<StrokeSpec>, Box<dyn Error>> {
    if !kind.base.is_empty() { run_strokes(canvas, &specs(kind.base, canvas.primary), None)?; }
    Ok(match kind.workload {
        Workload::Strokes(strokes) => specs(strokes, canvas.primary),
        Workload::LiquifyMulti(count, strokes) => {
            canvas.settle()?;
            let mut layers = vec![canvas.primary];
            for index in 1..count {
                let extra = canvas.add_layer(&format!("Liquify layer {index}"), 0)?;
                run_strokes(canvas, &specs(kind.base, extra), None)?;
                canvas.settle()?;
                layers.push(extra);
            }
            canvas.set_layer_selection(&layers)?;
            canvas.settle()?;
            specs(strokes, canvas.primary)
        }
        Workload::Pencil => pencil_hatching(canvas.primary),
        Workload::Layers => return layers(canvas),
        Workload::Painter(preset, diameter, opacity) => PAINTER_PATTERNS.iter().map(|(d, o, color, path)|
            StrokeSpec { layer: canvas.primary, brush: brush(preset, diameter * d, opacity * o, *color), samples: path.samples() }).collect(),
    })
}
fn layers(canvas: &mut Canvas) -> Result<Vec<StrokeSpec>, Box<dyn Error>> {
    let color = canvas.add_layer("Color wash", 1)?;
    let detail = canvas.add_layer("Texture detail", 0)?;
    canvas.set_layer_opacity(color, 0.68)?;
    canvas.set_layer_opacity(detail, 0.78)?;
    canvas.draw()?;
    let mut strokes = vec![
        StrokeSpec {
            layer: color,
            brush: brush(Preset::Paintbrush, 760.0, 0.76, [0.03, 0.2, 0.16, 1.0]),
            samples: lissajous(520, 1440.0, 1160.0, 0.8, 0.0),
        },
        StrokeSpec {
            layer: canvas.primary,
            brush: brush(Preset::GPen, 21.0, 0.95, [0.008, 0.008, 0.012, 1.0]),
            samples: lissajous(1000, 1660.0, 1320.0, 0.0, 0.7),
        },
    ];
    strokes.extend(pencil_hatching(detail).into_iter().take(6));
    Ok(strokes)
}

fn run_strokes(
    canvas: &mut Canvas,
    strokes: &[StrokeSpec],
    mut measurements: Option<&mut Vec<FrameMeasurement>>,
) -> Result<(), String> {
    for stroke in strokes {
        if canvas.engine.document().working.layer_selection.len() <= 1 {
            canvas.set_active_layer(stroke.layer)?;
        }
        canvas.set_brush(stroke.brush)?;
        for start in (0..stroke.samples.len()).step_by(EVENTS_PER_FRAME) {
            let end = (start + EVENTS_PER_FRAME).min(stroke.samples.len());
            let events = (start..end)
                .map(|index| {
                    canvas.next_event(stroke.samples[index], phase(index, stroke.samples.len()))
                })
                .collect::<Vec<_>>();
            let commit = end == stroke.samples.len();
            let started = Instant::now();
            let submit = canvas.submit(&events);
            let draw = canvas.draw();
            let mut submit_micros = started.elapsed().as_micros().min(u64::MAX as u128) as u64;
            submit?;
            draw?;
            submit_micros += canvas.drain_submitted()?;
            let drained_micros = started.elapsed().as_micros();
            canvas.wait_idle()?;
            if std::env::var_os("CAPY_TRACE_SLOW_FRAMES").is_some()
                && started.elapsed().as_millis() > 8
            {
                eprintln!(
                    "slow frame start={start} commit={commit} measured={} cpu_us={submit_micros} drained_us={drained_micros} completed_us={}",
                    measurements.is_some(),
                    started.elapsed().as_micros()
                );
            }
            if let Some(output) = measurements.as_deref_mut() {
                output.push(FrameMeasurement {
                    backing_reserved_bytes: canvas.raster_metrics().raster_backing_reserved_bytes,
                    submit_micros,
                    completed_micros: started.elapsed().as_micros().min(u64::MAX as u128) as u64,
                    commit,
                });
            }
        }
    }
    Ok(())
}

fn times(measurements: &[FrameMeasurement], commit: bool, field: fn(&FrameMeasurement) -> u64) -> Vec<u64> {
    let mut values: Vec<_> = measurements.iter().filter(|m| m.commit == commit).map(field).collect();
    values.sort_unstable();
    values
}

fn summarize(
    kind: &Scenario,
    repeats: usize,
    measurements: &[FrameMeasurement],
    metrics: &GpuRasterMetrics,
    storage_bytes: u64,
) -> BenchResult {
    let move_times = times(measurements, false, |m| m.completed_micros);
    let submit_times = times(measurements, false, |m| m.submit_micros);
    let commit_times = times(measurements, true, |m| m.completed_micros);
    let commit_submit_times = times(measurements, true, |m| m.submit_micros);
    BenchResult {
        samples: measurements.to_vec(),
        backing_reserved_bytes: measurements
            .iter()
            .map(|m| m.backing_reserved_bytes)
            .max()
            .unwrap_or(0),
        name: kind.name,
        repeats,
        frames: measurements.len(),
        p50_micros: quantile_sorted(&move_times, 0.50),
        p95_micros: quantile_sorted(&move_times, 0.95),
        p99_micros: quantile_sorted(&move_times, 0.99),
        max_micros: move_times.last().copied().unwrap_or(0),
        submit_p95_micros: quantile_sorted(&submit_times, 0.95),
        submit_p50_micros: quantile_sorted(&submit_times, 0.5),
        submit_p99_micros: quantile_sorted(&submit_times, 0.99),
        commit_submit_p99_micros: quantile_sorted(&commit_submit_times, 0.99),
        over_budget: move_times
            .iter()
            .filter(|micros| **micros > FRAME_BUDGET_MICROS)
            .count(),
        commit_over_budget: commit_times
            .iter()
            .filter(|micros| **micros > FRAME_BUDGET_MICROS)
            .count(),
        dabs: metrics.dabs,
        candidate_pixels: metrics.raster_candidate_pixels,
        composited_pixels: metrics.composited_pixels,
        paint_pages: metrics.paint_pages,
        preview_pages: metrics.preview_pages,
        coverage_pages: metrics.coverage_pages,
        material_pages: metrics.material_pages,
        storage_bytes,
        commit_p99_micros: quantile_sorted(&commit_times, 0.99),
    }
}

fn print_result(result: &BenchResult) {
    println!(
        "{:<28} frames {:>4}  move p50 {:>7.3} ms  p95 {:>7.3} ms  p99 {:>7.3} ms  pen-up p99 {:>7.3} ms  submit p95 {:>7.3} ms  >8.33ms move/pen {:>3}/{:<3}",
        result.name,
        result.frames,
        result.p50_micros as f64 / 1000.0,
        result.p95_micros as f64 / 1000.0,
        result.p99_micros as f64 / 1000.0,
        result.commit_p99_micros as f64 / 1000.0,
        result.submit_p95_micros as f64 / 1000.0,
        result.over_budget,
        result.commit_over_budget,
    );
}

// Serialize the measurements already collected by the timing loop, after all
// scenarios finish. Retaining individual samples permits matched-stroke and
// tail analysis without adding logging or file I/O to frame creation.
fn write_frame_samples(path: &Path, results: &[BenchResult]) -> Result<(), Box<dyn Error>> {
    use std::io::Write;
    let mut output = BufWriter::new(File::create(path)?);
    writeln!(output, "scenario,space,depth,repetition,stroke,frame,commit,submit_us,completed_us,backing_reserved_bytes")?;
    let color = document_color();
    let space = RgbSpace::ALL.iter().position(|v| *v == color.space).unwrap();
    let depth = color.depth.bits();
    for result in results {
        let per_repeat = result.samples.len() / result.repeats;
        let mut stroke = 1;
        for (i, sample) in result.samples.iter().enumerate() {
            if i % per_repeat == 0 { stroke = 1; }
            writeln!(output, "{},{},{},{},{},{},{},{},{},{}",
                result.name, space, depth, i / per_repeat + 1, stroke, i % per_repeat + 1,
                sample.commit, sample.submit_micros, sample.completed_micros, sample.backing_reserved_bytes)?;
            if sample.commit { stroke += 1; }
        }
    }
    output.flush()?;
    Ok(())
}

fn write_report(path: &Path, results: &[BenchResult]) -> Result<(), Box<dyn Error>> {
    let probe = Canvas::new().map_err(|error| format!("GPU probe failed: {error}"))?;
    let gpu = probe.engine.backend().adapter().get_info();
    let mode = document_mode();
    let mut report = format!(
        "# GPU raster benchmark — 4096×4096\n\n\
         Adapter: `{}`; backend {:?}; device type {:?}.\n\n\
         Document: {mode}.\n\n\
         Release build with debug symbols. Each frame submits eight simulated coalesced pen samples to `CanvasEngine`, renders one frame, then waits for that submission to complete. Every scenario has at least 32 visible paint layers. Each repetition creates a fresh canvas, warms the complete scenario, undoes the warm-up strokes, and contributes every measured frame to the reported distribution. Setup, shader/pipeline creation, canvas allocation, scenario warm-up/undo, brush selection, layer creation, and PNG export are outside the timing window. Submit latency is the production non-blocking path; completed-work latency serializes each measured frame to isolate its GPU work. Concurrent system/GPU load is not controlled, so these are reproducible workload references rather than cross-machine scores.\n\n\
         | scenario | state features | repeats | frames | move completed p50 ms | move completed p95 ms | move completed p99 ms | pen-up completed p99 ms | max move ms | submit p95 ms | move/pen-up frames > 8.33 ms | dabs | conservative contact Mpx | composite visits Mpx | paint pages | coverage pages | material pages | preview pages | resident canvas MiB |\n\
         |---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n",
        gpu.name, gpu.backend, gpu.device_type,
    );
    for result in results {
        report.push_str(&format!(
            "| {} | {} | {} | {} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} | {}/{} | {} | {:.1} | {:.1} | {} | {} | {} | {} | {:.1} |\n",
            result.name,
            Scenario::parse(result.name).map_or("existing path", |s| s.features),
            result.repeats,
            result.frames,
            result.p50_micros as f64 / 1000.0,
            result.p95_micros as f64 / 1000.0,
            result.p99_micros as f64 / 1000.0,
            result.commit_p99_micros as f64 / 1000.0,
            result.max_micros as f64 / 1000.0,
            result.submit_p95_micros as f64 / 1000.0,
            result.over_budget,
            result.commit_over_budget,
            result.dabs,
            result.candidate_pixels as f64 / 1_000_000.0,
            result.composited_pixels as f64 / 1_000_000.0,
            result.paint_pages,
            result.coverage_pages,
            result.material_pages,
            result.preview_pages,
            result.storage_bytes as f64 / (1024.0 * 1024.0),
        ));
    }
    report.push_str("\nCPU input submission and frame creation exclude GPU/capture-capacity waits; deferred input is drained before recording completion. Warm-up undo must submit its actual restoration frame before measurement. Background tile backing remains asynchronous.\n\n| scenario | CPU p50 ms | CPU p95 ms | CPU p99 ms | pen-up CPU p99 ms | capture allocated/reserved peak MiB |\n|---|---:|---:|---:|---:|---:|\n");
    for result in results {
        report.push_str(&format!(
            "| {} | {:.3} | {:.3} | {:.3} | {:.3} | {:.1} |\n",
            result.name,
            result.submit_p50_micros as f64 / 1000.,
            result.submit_p95_micros as f64 / 1000.,
            result.submit_p99_micros as f64 / 1000.,
            result.commit_submit_p99_micros as f64 / 1000.,
            result.backing_reserved_bytes as f64 / 1048576.
        ));
    }
    report.push_str(
        "\nThe 120 Hz budget is 8.33 ms for both move and pen-up work. These offscreen completed-work results exclude surface acquisition and presentation scheduling; target-device acceptance still requires input-to-present traces. Conservative contact pixels sum rotated contact bounding rectangles.\n",
    );
    let pass = results.iter().all(|result| {
        result.p99_micros < FRAME_BUDGET_MICROS && result.commit_p99_micros < FRAME_BUDGET_MICROS
    });
    report.push_str(&format!(
        "\n120 Hz completed-work gate: **{}**.\n",
        if pass { "PASS" } else { "FAIL" }
    ));
    fs::write(path, report)?;
    Ok(())
}

fn write_gallery(output_dir: &Path, results: &[BenchResult]) -> Result<(), Box<dyn Error>> {
    let mut html = String::from(
        "<!doctype html><meta charset=\"utf-8\"><title>Layer GPU brush gallery</title>\
         <style>body{font:16px system-ui;background:#18191c;color:#eee;margin:32px}\
         main{display:grid;grid-template-columns:repeat(auto-fit,minmax(300px,1fr));gap:24px}\
         figure{margin:0;background:#24262b;padding:12px;border-radius:8px}\
         img{display:block;width:100%;height:auto;background:white}figcaption{padding:10px 2px 2px}</style>\
         <h1>Layer GPU brush benchmark gallery</h1><main>",
    );
    for result in results {
        let label = result.name.replace('_', " ");
        html.push_str(&format!(
            "<figure><img src=\"{}.png\" alt=\"{} brush benchmark\"><figcaption>{}</figcaption></figure>",
            result.name, label, label
        ));
    }
    html.push_str("</main>");
    fs::write(output_dir.join("index.html"), html)?;
    Ok(())
}

const fn brush(preset: Preset, diameter: f32, opacity: f32, color: [f32; 4]) -> Brush {
    Brush {
        preset,
        diameter,
        opacity,
        color,
    }
}

fn lissajous(
    count: usize,
    radius_x: f32,
    radius_y: f32,
    phase_x: f32,
    phase_y: f32,
) -> Vec<Sample> {
    (0..count)
        .map(|index| {
            let t = index as f32 / (count - 1) as f32 * std::f32::consts::TAU;
            Sample {
                x: 2048.0 + radius_x * (t * 2.0 + phase_x).sin(),
                y: 2048.0 + radius_y * (t * 3.0 + phase_y).sin(),
                pressure: (0.58 + 0.34 * (t * 5.0 + 0.2).sin()).clamp(0.08, 1.0),
            }
        })
        .collect()
}

fn bezier(count: usize, control: [(f32, f32); 4]) -> Vec<Sample> {
    (0..count)
        .map(|index| {
            let t = index as f32 / (count - 1) as f32;
            let inverse = 1.0 - t;
            let a = inverse * inverse * inverse;
            let b = 3.0 * inverse * inverse * t;
            let c = 3.0 * inverse * t * t;
            let d = t * t * t;
            Sample {
                x: a * control[0].0 + b * control[1].0 + c * control[2].0 + d * control[3].0,
                y: a * control[0].1 + b * control[1].1 + c * control[2].1 + d * control[3].1,
                pressure: 0.18 + 0.8 * (std::f32::consts::PI * t).sin(),
            }
        })
        .collect()
}

fn pencil_hatching(layer: OccurrenceHandle) -> Vec<StrokeSpec> {
    let mut strokes = Vec::with_capacity(12);
    for line in 0..12 {
        let offset = 320.0 + line as f32 * 285.0;
        let reverse = line % 2 != 0;
        let samples = (0..360)
            .map(|index| {
                let t = index as f32 / 359.0;
                let t = if reverse { 1.0 - t } else { t };
                Sample {
                    x: 240.0 + t * 3600.0,
                    y: (offset + (t * std::f32::consts::TAU * 1.4).sin() * 150.0)
                        .clamp(120.0, 3976.0),
                    pressure: 0.22 + 0.64 * (std::f32::consts::PI * t).sin(),
                }
            })
            .collect();
        strokes.push(StrokeSpec {
            layer,
            brush: brush(Preset::Pencil, 84.0, 0.74, [0.012, 0.014, 0.018, 1.0]),
            samples,
        });
    }
    strokes
}

fn quantile_sorted(values: &[u64], fraction: f32) -> u64 {
    let index = ((values.len().saturating_sub(1)) as f32 * fraction).round() as usize;
    values.get(index).copied().unwrap_or(0)
}
