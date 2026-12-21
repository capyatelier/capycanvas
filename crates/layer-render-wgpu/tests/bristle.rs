//! Bristle paintbrush invariants, exercised through real input and GPU painting.
mod support;
use layer_core::*;
use layer_engine::{
    CanvasEngine, InstantFeedbackConfig, SampleFlags, ToolKind, ViewTransform,
    input_queue,
};
use layer_render::{CanvasRenderer, ViewState};
use layer_render_wgpu::WgpuRasterizer;

struct Pose {
    position: [f32; 2],
    pressure: f32,
    tilt: [f32; 2],
    twist: Option<f32>,
}

/// Paints one stroke of `samples` spans, stopping early without a pen-up after
/// `until`, and presents a frame every `cadence` samples.
fn paint(
    brush: BrushSnapshot,
    extent: [u32; 2],
    samples: u64,
    until: u64,
    cadence: u64,
    feedback: bool,
    pose: impl Fn(f32) -> Pose,
) -> Vec<u8> {
    paint_at(brush, extent, 1., Input { samples, until, cadence, span_ns: 4_000_000, tool: ToolKind::Pen }, feedback, pose)
}

#[derive(Clone, Copy)]
struct Input {
    samples: u64,
    until: u64,
    cadence: u64,
    span_ns: u64,
    tool: ToolKind,
}

fn paint_at(
    brush: BrushSnapshot,
    extent: [u32; 2],
    scale: f32,
    input: Input,
    feedback: bool,
    pose: impl Fn(f32) -> Pose,
) -> Vec<u8> {
    let mut canvas = Canvas::new(extent, scale, feedback);
    canvas.engine.set_brush(brush).unwrap();
    canvas.stroke(input, pose);
    canvas.pixels()
}

struct Canvas {
    engine: CanvasEngine<WgpuRasterizer>,
    input: layer_engine::InputProducer<layer_engine::PenEvent>,
    time: u64,
}

impl Canvas {
    fn new(extent: [u32; 2], scale: f32, feedback: bool) -> Self {
        let (input, consumer) = input_queue(1024);
        let mut engine = CanvasEngine::new(
            WgpuRasterizer::new_native_headless(color::DocumentColor::default()).unwrap(),
            Document::new(layer_core::PortableId::random(), extent[0], extent[1], layer_core::DocumentNames { paint: "Current ink".into(), paper: "Paper".into() }),
            consumer,
            ViewState {
                width_px: extent[0],
                height_px: extent[1],
                document_to_surface: [scale, 0., 0., scale, 0., 0.],
            },
            ViewTransform::IDENTITY,
        )
        .unwrap();
        engine
            .set_instant_feedback(InstantFeedbackConfig { enabled: feedback, ..Default::default() })
            .unwrap();
        engine.render_frame_at(0).unwrap();
        Self { engine, input, time: 1_000_000_000 }
    }

    fn stroke(&mut self, Input { samples, until, cadence, span_ns, tool }: Input, pose: impl Fn(f32) -> Pose) {
        for i in 0..=samples.min(until) {
            self.time += span_ns;
            let time = self.time;
            let pose = pose(i as f32 / samples as f32);
            let mut event = support::pen_sample(i, samples, time,
                Point { x: pose.position[0], y: pose.position[1] });
            event.tool = tool;
            event.sequence = time;
            event.pressure = pose.pressure;
            event.tilt_radians = pose.tilt;
            event.twist_radians = pose.twist.unwrap_or(0.);
            event.flags = if pose.twist.is_some() {
                SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::BARREL_TWIST.0)
            } else {
                SampleFlags::PRIMARY
            };
            self.input.push(event).unwrap();
            if i % cadence == 0 || i == samples || i == until {
                support::drain_input(&mut self.engine, time, true);
            }
        }
        if until >= samples { support::settle(&mut self.engine, self.time); }
    }

    fn pixels(mut self) -> Vec<u8> {
        self.engine.backend_mut().readback_srgb_rgba8().unwrap()
    }
}

fn ink(bytes: &[u8], top: usize, bottom: usize) -> f64 {
    (top..bottom)
        .flat_map(|y| (64..192).map(move |x| (255 - bytes[(y * 256 + x) * 4]) as f64))
        .sum()
}

fn render(brush: BrushSnapshot, pressure: f32, cadence: u64, feedback: bool) -> Vec<u8> {
    render_extent(brush, pressure, cadence, feedback, [256; 2])
}

fn render_extent(brush: BrushSnapshot, pressure: f32, cadence: u64, feedback: bool, extent: [u32; 2]) -> Vec<u8> {
    paint(brush, extent, 64, 64, cadence, feedback, |t| Pose {
        position: [extent[0] as f32 * (0.125 + t * 0.75), extent[1] as f32 * 0.5],
        pressure,
        tilt: [0.; 2],
        twist: None,
    })
}

fn render_bristle_line(brush: BrushSnapshot, degrees: f32, extent: [u32; 2], tilt: [f32; 2], twist: Option<f32>) -> Vec<u8> {
    let (sin, cos) = degrees.to_radians().sin_cos();
    let center = [extent[0] as f32 * 0.5, extent[1] as f32 * 0.5];
    render_bristle_path(brush, extent, 120, 120, 0.7, tilt, twist, |t| {
        let s = (t - 0.5) * 300.;
        [center[0] + cos * s, center[1] + sin * s]
    })
}

#[allow(clippy::too_many_arguments)]
fn render_bristle_path(
    brush: BrushSnapshot,
    extent: [u32; 2],
    samples: u64,
    until: u64,
    pressure: f32,
    tilt: [f32; 2],
    twist: Option<f32>,
    path: impl Fn(f32) -> [f32; 2],
) -> Vec<u8> {
    paint(brush, extent, samples, until, 4, false, |t| Pose { position: path(t), pressure, tilt, twist })
}

#[test]
fn bristle_paint_scales_with_the_configured_size_and_preserves_frame_cadence() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 64.;
    brush
        .contact
        .as_mut()
        .unwrap()
        .bristles
        .as_mut()
        .unwrap()
        .load = 0.65;
    let small = render(brush.clone(), 0.8, 1, false);
    let predicted = render(brush.clone(), 0.8, 8, true);
    let maximum = small
        .iter()
        .zip(&predicted)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap();
    assert!(
        maximum <= 5,
        "frame grouping/prediction changed bristles: {maximum}"
    );
    brush.diameter *= 2.;
    let large = render_extent(brush.clone(), 0.8, 4, false, [512; 2]);
    let mut difference = 0.;
    for y in 80..176 {
        for x in 48..208 {
            let averaged = (0..2)
                .flat_map(|dy| (0..2).map(move |dx| (2 * y + dy) * 512 + 2 * x + dx))
                .map(|p| f64::from(large[p * 4]))
                .sum::<f64>()
                / 4.;
            difference += (f64::from(small[(y * 256 + x) * 4]) - averaged).abs();
        }
    }
    assert!(
        difference / (96. * 160.) < 8.,
        "material changed scale: {}",
        difference / (96. * 160.)
    );
    brush.diameter = 64.;
    brush
        .contact
        .as_mut()
        .unwrap()
        .bristles
        .as_mut()
        .unwrap()
        .texture_scale = 2.;
    let coarse = render(brush.clone(), 0.8, 4, false);
    assert!(
        small
            .iter()
            .zip(&coarse)
            .filter(|(a, b)| a.abs_diff(**b) > 20)
            .count()
            > 200,
        "bristle scale must visibly change texture"
    );
    brush
        .contact
        .as_mut()
        .unwrap()
        .bristles
        .as_mut()
        .unwrap()
        .load = 0.;
    let empty = render(brush, 0.8, 4, false);
    assert!(
        empty.as_chunks::<4>().0.iter().all(|p| p[0] == 255),
        "empty brush must deposit no paint"
    );
}

#[test]
fn bristle_pressure_lean_and_roll_preserve_committed_paint_with_prediction() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 52.;
    let draw = |cadence, feedback| paint(brush.clone(), [256; 2], 64, 64, cadence, feedback, |t| {
        let turn = t * std::f32::consts::TAU;
        Pose {
            position: [256. * (0.125 + t * 0.75), 256. * (0.5 + turn.sin() * 0.12)],
            pressure: 0.08 + 0.9 * (t * std::f32::consts::PI).sin(),
            tilt: [0.9 * turn.cos(), 0.9 * turn.sin()],
            twist: Some(5.8 + turn),
        }
    });
    let real = draw(1, false);
    let predicted = draw(8, true);
    assert!(ink(&real, 70, 186) > 10_000.);
    let error = real.iter().zip(&predicted).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
    assert!(error <= 5, "coupled pressure/tilt/twist changed committed paint by {error}");
}

#[test]
fn bristle_fan_keeps_a_steady_solid_band_at_every_angle_lean_and_roll() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 90.;
    brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().load = 1.;
    let extent = [512_u32; 2];
    let upright = [0_f32, 30., 60., 80., 90.].map(|degrees| (degrees, [0.; 2], None));
    let rolled = [(0., [0.9, 0.], Some(0.9)), (0., [0.9, 0.], Some(-0.9)), (45., [0.6, 0.6], Some(2.0))];
    for (degrees, tilt, twist) in upright.into_iter().chain(rolled) {
        let bytes = render_bristle_line(brush.clone(), degrees, extent, tilt, twist);
        let painted = |x: f32, y: f32| {
            let (x, y) = (x.round() as i32, y.round() as i32);
            (0..extent[0] as i32).contains(&x) && (0..extent[1] as i32).contains(&y)
                && bytes[(y as usize * extent[0] as usize + x as usize) * 4 + 3] > 0
                && bytes[(y as usize * extent[0] as usize + x as usize) * 4] < 250
        };
        let (sin, cos) = degrees.to_radians().sin_cos();
        let mut holes = 0;
        let widths: Vec<f32> = (-80..=80)
            .map(|s| {
                let base = [256. + cos * s as f32, 256. + sin * s as f32];
                let across: Vec<i32> = (-60..=60)
                    .filter(|&o| painted(base[0] - sin * o as f32, base[1] + cos * o as f32))
                    .collect();
                if let (Some(&low), Some(&high)) = (across.first(), across.last()) {
                    let quarter = (high - low) / 4;
                    holes += (low + quarter..=high - quarter).filter(|o| !across.contains(o)).count();
                }
                across.len() as f32
            })
            .collect();
        let label = format!("{degrees} degrees, tilt {tilt:?}, twist {twist:?}");
        let mean = widths.iter().sum::<f32>() / widths.len() as f32;
        let step = widths.windows(4).fold(0_f32, |m, run| m.max((run[3] - run[0]).abs()));
        assert!(mean > 8., "{label}: the stroke must paint a band, width {mean}");
        assert!(step <= 3., "{label}: the width jumps by {step}: {widths:?}");
        assert_eq!(holes, 0, "{label}: a loaded brush leaves no gaps in the middle of its band");
    }
}

#[test]
fn a_bristle_stroke_paints_over_its_own_earlier_passes() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 90.;
    brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().load = 1.;
    let corners = [[100., 256.], [400., 256.], [400., 120.], [250., 120.], [250., 420.]];
    let leg = |t: f32, legs: usize| {
        let x = t * legs as f32;
        let i = (x.floor() as usize).min(legs - 1);
        let f = x - i as f32;
        let (a, b) = (corners[i], corners[i + 1]);
        [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
    };
    let first = render_bristle_path(brush.clone(), [512; 2], 100, 100, 0.7, [0.; 2], None, |t| leg(t, 1));
    let crossed = render_bristle_path(brush, [512; 2], 400, 400, 0.7, [0.; 2], None, |t| leg(t, 4));
    let changed = |x0: usize, x1: usize, y0: usize, y1: usize| {
        let mut count = 0;
        for y in y0..y1 {
            for x in x0..x1 {
                let i = (y * 512 + x) * 4;
                count += usize::from((0..3).any(|c| first[i + c].abs_diff(crossed[i + c]) > 12));
            }
        }
        count as f32 / ((x1 - x0) * (y1 - y0)) as f32
    };
    let untouched = changed(130, 200, 236, 276);
    let crossing = changed(246, 254, 236, 276);
    assert!(untouched < 0.01, "the earlier pass is replayed identically: {untouched}");
    assert!(crossing > 0.3, "the later pass must paint on top where it crosses: {crossing}");
}

#[test]
fn a_bristle_stroke_shows_the_paint_under_the_brush_before_its_hairs_leave() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 90.;
    brush.stabilization.strength = 0.;
    brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().load = 1.;
    let path = |t: f32| [106. + t * 300., 256.];
    let drawing = render_bristle_path(brush.clone(), [512; 2], 120, 60, 0.7, [0.; 2], None, path);
    let released = render_bristle_path(brush.clone(), [512; 2], 60, 60, 0.7, [0.; 2], None, |t| [106. + 150. * t, 256.]);
    let lifted = render_bristle_path(brush, [512; 2], 120, 120, 0.7, [0.; 2], None, path);
    let ink = |bytes: &[u8], x0: usize, x1: usize| {
        let mut ink = 0.;
        for y in 236..276 {
            for x in x0..x1 {
                ink += f64::from(255 - bytes[(y * 512 + x) * 4 + 1]);
            }
        }
        ink / ((x1 - x0) * 40) as f64
    };
    let under = ink(&drawing, 246, 262);
    let behind = ink(&drawing, 150, 230);
    assert!(under > behind * 0.8, "the paint under the brush shows while drawing: {under} vs {behind}");
    let reference = ink(&released, 252, 260);
    let apart = (236..276)
        .flat_map(|y| (252..260).flat_map(move |x| (0..3).map(move |c| (y * 512 + x) * 4 + c)))
        .map(|i| drawing[i].abs_diff(released[i]))
        .max()
        .unwrap();
    assert!(reference > 150. && apart <= 5,
        "the paint under the brush matches lifting it there: {apart} apart over a reference of {reference}");
    let mut changed = 0;
    for y in 200..312 {
        for x in 150..230 {
            let i = (y * 512 + x) * 4;
            changed += usize::from((0..3).any(|c| drawing[i + c].abs_diff(lifted[i + c]) > 12));
        }
    }
    assert!(changed < 40, "paint the hairs have left does not change: {changed} pixels");
}

#[test]
fn a_light_bristle_tap_misses_some_hair_tips_and_a_heavy_one_is_solid() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 150.;
    brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().load = 1.;
    let filled = |pressure: f32| {
        let bytes = render_bristle_path(brush.clone(), [512; 2], 20, 20, pressure, [0.5, 0.], Some(0.), |_| [256., 256.]);
        let painted = |x: usize, y: usize| bytes[(y * 512 + x) * 4 + 1] < 250;
        let rows: Vec<bool> = (0..512).map(|y| (0..512).any(|x| painted(x, y))).collect();
        let columns: Vec<bool> = (0..512).map(|x| (0..512).any(|y| painted(x, y))).collect();
        let extent = |lines: &[bool]| {
            let first = lines.iter().position(|&l| l).unwrap();
            let last = lines.iter().rposition(|&l| l).unwrap();
            (first, last)
        };
        let (rows, columns) = (extent(&rows), extent(&columns));
        let along_rows = rows.1 - rows.0 > columns.1 - columns.0;
        let (first, last) = if along_rows { rows } else { columns };
        let lines = (first..=last)
            .filter(|&i| (0..512).any(|j| if along_rows { painted(j, i) } else { painted(i, j) }))
            .count();
        lines as f32 / (last - first + 1) as f32
    };
    let light = filled(0.15);
    let heavy = filled(0.9);
    assert!(light < 0.97, "a light tap leaves gaps across its imprint: {light}");
    assert!(heavy > 0.99, "a heavy tap is solid: {heavy}");
}

#[test]
fn a_dragged_bristle_stroke_smears_its_pen_down_imprint_into_streaks() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 90.;
    brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().load = 1.;
    let bytes = render_bristle_line(brush, 0., [512; 2], [0.; 2], None);
    let grain = |x0: usize, x1: usize| {
        let (mut along, mut across) = (0., 0.);
        for y in 236..276 {
            for x in x0..x1 {
                let at = |x: usize, y: usize| f64::from(bytes[(y * 512 + x) * 4 + 1]);
                along += (at(x + 1, y) - at(x, y)).abs();
                across += (at(x, y + 1) - at(x, y)).abs();
            }
        }
        along / across.max(1.)
    };
    let start = grain(104, 124);
    let body = grain(220, 300);
    assert!(start < body * 2. + 0.1, "pen-down must be streaked like the body, not stamped: {start} vs {body}");
}

#[test]
fn bristle_pen_down_leaves_an_imprint_no_denser_than_the_stroke() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 90.;
    brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().load = 1.;
    let bytes = render_bristle_line(brush, 0., [512; 2], [0.; 2], None);
    let density = |x0: usize, x1: usize| {
        let mut ink = 0.;
        for y in 216..296 {
            for x in x0..x1 {
                ink += f64::from(255 - bytes[(y * 512 + x) * 4 + 1]);
            }
        }
        ink / ((x1 - x0) * 80) as f64
    };
    let start = density(98, 112);
    let body = density(200, 312);
    assert!(body > 60., "the loaded body must be painted: {body}");
    assert!(start < body * 1.1, "pen-down must not be denser than the body: {start} vs {body}");
}

#[test]
fn a_zoomed_out_preview_commits_the_same_paint() {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 120.;
    brush.stabilization.strength = 0.;
    let input = Input { samples: 80, until: 80, cadence: 4, span_ns: 4_000_000, tool: ToolKind::Pen };
    let stroke = |scale| paint_at(brush.clone(), [512; 2], scale, input, true, |t| {
        let a = t * 4.;
        Pose { position: [256. + a.cos() * 150., 256. + a.sin() * 110.], pressure: 0.3 + 0.6 * (t * 3.).sin().abs(),
            tilt: [0.5, 0.2], twist: None }
    });
    assert!(stroke(1.) == stroke(0.1), "coarse previews must not reach committed paint");
}

#[test]
fn a_light_bristle_stroke_has_no_seams_where_its_spans_join() {
    let brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    let bytes = render_bristle_path(brush, [512; 2], 120, 120, 0.3, [0.; 2], None, |t| [106. + 300. * t, 256.]);
    let painted = |x: usize, y: usize| bytes[(y * 512 + x) * 4 + 1] < 245;
    let breaks: Vec<(usize, usize)> = (110..400)
        .map(|x| (x, (150..360).filter(|&y| !painted(x, y) && painted(x - 2, y) && painted(x + 2, y)).count()))
        .filter(|&(_, rows)| rows > 1)
        .collect();
    assert!((110..400).any(|x| painted(x, 256)), "the stroke paints");
    assert!(breaks.is_empty(), "columns break across the stroke where its spans join: {breaks:?}");
}

fn clump_brush(groups: u8) -> BrushSnapshot {
    let mut brush = default_brush(DefaultBrushPreset::BristlePaintbrush);
    brush.diameter = 90.;
    let bristles = brush.contact.as_mut().unwrap().bristles.as_mut().unwrap();
    (bristles.load, bristles.groups, bristles.gap, bristles.stagger) = (1., groups, 0.3, 0.6);
    brush
}

fn keep(name: &str, render: impl FnOnce() -> Vec<u8>) {
    let Ok(directory) = std::env::var("LAYER_TEST_ARTIFACTS") else { return };
    let bytes = render();
    let side = ((bytes.len() / 4) as f64).sqrt() as u32;
    let file = std::fs::File::create(std::path::Path::new(&directory).join(format!("{name}.png"))).unwrap();
    let mut encoder = png::Encoder::new(file, side, side);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&bytes).unwrap();
}

fn painted(bytes: &[u8], x: usize, y: usize) -> bool {
    bytes[(y * 512 + x) * 4 + 1] < 245
}

fn profile(bytes: &[u8], lines: std::ops::Range<usize>, rows: bool) -> Vec<f32> {
    (0..512)
        .map(|i| {
            let count = lines.clone().filter(|&j| if rows { painted(bytes, j, i) } else { painted(bytes, i, j) }).count();
            count as f32 / lines.len() as f32
        })
        .collect()
}

fn band(profile: &[f32]) -> Option<(usize, usize)> {
    Some((profile.iter().position(|&p| p > 0.5)?, profile.iter().rposition(|&p| p > 0.5)?))
}

fn dry(profile: &[f32]) -> Vec<usize> {
    band(profile).map_or_else(Vec::new, |(first, last)| (first..=last).filter(|&i| profile[i] < 0.15).collect())
}

fn dry_rows(bytes: &[u8], columns: std::ops::Range<usize>) -> f32 {
    let windows: Vec<usize> = columns.step_by(10).map(|x| dry(&profile(bytes, x..x + 10, true)).len()).collect();
    windows.iter().sum::<usize>() as f32 / windows.len() as f32
}

fn near(lines: &[usize], line: usize) -> bool {
    (line.saturating_sub(1)..=line + 1).any(|line| lines.contains(&line))
}

fn tracks(profile: &[f32]) -> usize {
    profile.windows(2).filter(|pair| pair[0] <= 0.5 && pair[1] > 0.5).count() + usize::from(profile[0] > 0.5)
}

fn clump_line(brush: BrushSnapshot, pressure: impl Fn(f32) -> f32, tilt: [f32; 2], tool: ToolKind) -> Vec<u8> {
    let input = Input { samples: 120, until: 120, cadence: 4, span_ns: 4_000_000, tool };
    paint_at(brush, [512; 2], 1., input, false, |t| Pose { position: [106. + 300. * t, 256.], pressure: pressure(t), tilt, twist: None })
}

#[test]
fn bristle_clumps_off_paint_exactly_as_an_even_fan() {
    let stock = default_brush(DefaultBrushPreset::BristlePaintbrush);
    let mut unclumped = clump_brush(0);
    unclumped.diameter = stock.diameter;
    unclumped.contact.as_mut().unwrap().bristles.as_mut().unwrap().load = stock.contact.unwrap().bristles.unwrap().load;
    let ramp = |t: f32| 0.05 + 0.95 * t;
    let tilted = [0.6, 0.3];
    assert!(
        clump_line(stock, ramp, tilted, ToolKind::Pen) == clump_line(unclumped, ramp, tilted, ToolKind::Pen),
        "gap and unevenness without clumps change nothing"
    );
}

#[test]
fn light_clumped_strokes_leave_dry_tracks_that_pressing_closes() {
    let ramp = |t: f32| 0.05 + 0.95 * t;
    let clumps = clump_line(clump_brush(5), ramp, [0.; 2], ToolKind::Pen);
    let even = clump_line(clump_brush(0), ramp, [0.; 2], ToolKind::Pen);
    keep("pressure-ramp-on", || clumps.clone());
    keep("pressure-ramp-off", || even.clone());
    let (light, heavy) = (profile(&clumps, 170..220, true), profile(&clumps, 330..380, true));
    let (light_dry, heavy_dry) = (dry_rows(&clumps, 170..220), dry_rows(&clumps, 330..380));
    let even_dry = dry_rows(&even, 170..220);
    let light_tracks = tracks(&profile(&clumps, 193..197, true));
    assert!(light_dry >= even_dry + 4. && light_tracks >= 2,
        "a light stroke prints separate clumps: {light_dry} dry rows against {even_dry} unclumped, {light_tracks} tracks");
    assert!(heavy_dry * 3. <= light_dry, "pressing closes the gaps: {light_dry} dry rows light, {heavy_dry} heavy");
    let (light_band, heavy_band) = (band(&light).unwrap(), band(&heavy).unwrap());
    assert!(heavy_band.1 - heavy_band.0 > light_band.1 - light_band.0, "pressing lands the outer clumps too");

    let constant = |pressure: f32| move |_| pressure;
    let mouse = clump_line(clump_brush(5), constant(1.), [0.; 2], ToolKind::Mouse);
    keep("mouse-on", || mouse.clone());
    keep("mouse-off", || clump_line(clump_brush(0), constant(1.), [0.; 2], ToolKind::Mouse));
    let pen = clump_line(clump_brush(5), constant(0.2), [0.; 2], ToolKind::Pen);
    assert!(band(&profile(&mouse, 200..312, true)).is_some() && dry_rows(&pen, 200..312) >= 1.,
        "input without tilt paints clumps from pressure alone");
    let (mouse_dry, pen_dry) = (dry_rows(&mouse, 200..312), dry_rows(&pen, 200..312));
    assert!(mouse_dry < pen_dry, "a mouse bears down fully: {mouse_dry} vs {pen_dry}");
}

#[test]
fn clump_tracks_stay_put_when_a_stroke_is_split_finer_turns_or_lifts() {
    let curve = |t: f32| [106. + 300. * t, 256. + 50. * (t * std::f32::consts::TAU).sin()];
    let draw = |brush: BrushSnapshot, samples: u64| {
        let input = Input { samples, until: samples, cadence: 4, span_ns: 480_000_000 / samples, tool: ToolKind::Pen };
        paint_at(brush, [512; 2], 1., input, false, |t| Pose { position: curve(t), pressure: 0.3, tilt: [0.; 2], twist: None })
    };
    let coarse = draw(clump_brush(5), 40);
    let fine = draw(clump_brush(5), 160);
    keep("s-curve-on", || fine.clone());
    keep("s-curve-off", || draw(clump_brush(0), 160));
    let (mut compared, mut moved) = (0, Vec::new());
    for x in (150..370).step_by(12) {
        let (a, b) = (dry(&profile(&coarse, x..x + 4, true)), dry(&profile(&fine, x..x + 4, true)));
        compared += a.len() + b.len();
        moved.extend(a.iter().filter(|&&y| !near(&b, y)).chain(b.iter().filter(|&&y| !near(&a, y))).map(|&y| (x, y)));
    }
    assert!(compared > 40, "the curve shows its clumps: {compared} dry rows");
    assert!(moved.len() * 10 <= compared, "clumps moved when the stroke was split finer: {moved:?} of {compared}");

    let lifted = clump_line(clump_brush(5), |_| 0.3, [0.; 2], ToolKind::Pen);
    let body = dry(&profile(&lifted, 397..402, true));
    let lift = profile(&lifted, 404..408, true);
    let (top, bottom) = band(&lift).unwrap();
    let under: Vec<usize> = body.iter().copied().filter(|y| (top..=bottom).contains(y)).collect();
    assert!(under.len() >= 4, "the lift crosses the dry tracks: {body:?} within {top}..{bottom}");
    let open = dry(&lift);
    let filled: Vec<usize> = under.iter().copied().filter(|&y| !near(&open, y)).collect();
    assert!(filled.is_empty(), "lifting the brush leaves its clumps where they ran: {filled:?} of {under:?}");
}

fn gap_runs(profile: &[f32]) -> Vec<(f32, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for y in dry(profile) {
        match runs.last_mut() {
            Some((_, last)) if y - *last <= 3 => *last = y,
            _ => runs.push((y, y)),
        }
    }
    runs.into_iter().map(|(first, last)| ((first + last) as f32 / 2., last - first + 1)).collect()
}

#[test]
fn clump_gaps_pinch_and_wander_along_a_light_stroke() {
    let light = |diameter: f32, groups: u8| {
        let mut brush = clump_brush(groups);
        brush.diameter = diameter;
        clump_line(brush, |_| 0.3, [0.; 2], ToolKind::Pen)
    };
    let stroke = light(90., 5);
    keep("light-90-on", || stroke.clone());
    keep("light-90-off", || light(90., 0));
    keep("light-180-on", || light(180., 5));
    keep("light-180-off", || light(180., 0));
    let mut gaps: Vec<Vec<(usize, f32, usize)>> = Vec::new();
    for x in (130..380).step_by(4) {
        for (centre, width) in gap_runs(&profile(&stroke, x..x + 2, true)) {
            let follows = gaps.iter_mut()
                .filter(|gap| gap.last().is_some_and(|&(at, along, _)| x - at <= 16 && (along - centre).abs() <= 3.))
                .min_by(|a, b| (a.last().unwrap().1 - centre).abs().total_cmp(&(b.last().unwrap().1 - centre).abs()));
            match follows {
                Some(gap) => gap.push((x, centre, width)),
                None => gaps.push(vec![(x, centre, width)]),
            }
        }
    }
    let long: Vec<_> = gaps.iter().filter(|gap| gap.len() >= 12).collect();
    let summary: Vec<_> = long.iter().map(|gap| {
        let widths = gap.iter().map(|&(_, _, width)| width);
        let jump = gap.windows(2).map(|pair| (pair[1].1 - pair[0].1).abs() - (pair[0].2 + pair[1].2) as f32 / 2.).fold(-1., f32::max);
        (gap[0].1, widths.clone().min().unwrap(), widths.max().unwrap(), jump)
    }).collect();
    assert!(long.len() >= 2, "a light stroke shows its gaps along its length: {summary:?}");
    assert!(summary.iter().filter(|&&(_, _, widest, _)| widest >= 3).all(|&(.., jump)| jump <= 1.), "gaps run on without jumps: {summary:?}");
    assert!(summary.iter().filter(|&&(_, narrowest, widest, _)| widest >= narrowest + 3).count() >= 2,
        "gaps open and close along the stroke: {summary:?}");
}

#[test]
fn a_pressed_clumped_tap_keeps_its_gaps_until_pressed_hard() {
    let tap = |groups: u8, pressure: f32, twist: f32| {
        let mut brush = clump_brush(groups);
        brush.diameter = 150.;
        let input = Input { samples: 20, until: 20, cadence: 4, span_ns: 4_000_000, tool: ToolKind::Pen };
        paint_at(brush, [512; 2], 1., input, false, |_| Pose { position: [256., 256.], pressure, tilt: [0.5, 0.], twist: Some(twist) })
    };
    let across = |bytes: &[u8]| profile(bytes, 254..258, true);
    let light = tap(5, 0.3, 0.);
    let even = tap(0, 0.3, 0.);
    keep("tap-on", || light.clone());
    keep("tap-off", || even.clone());
    let (gaps, even_gaps) = (dry(&across(&light)), dry(&across(&even)));
    assert!(gaps.len() >= 4 && gaps.len() >= even_gaps.len() + 4, "a tap prints its clumps apart: {gaps:?} vs {even_gaps:?}");
    let heavy = dry(&across(&tap(5, 1., 0.)));
    assert!(heavy.len() * 3 <= gaps.len(), "a hard tap closes them: {heavy:?} vs {gaps:?}");

    let turned = dry(&across(&tap(5, 0.3, std::f32::consts::PI)));
    let mirrored: Vec<usize> = turned.iter().map(|&y| 511 - y).collect();
    let attached = gaps.iter().filter(|&&y| near(&mirrored, y)).count();
    assert!(attached * 10 >= gaps.len() * 8, "turning the barrel turns the clumps with the hairs: {gaps:?} vs {mirrored:?}");
}

#[test]
fn leaning_a_clumped_brush_lands_more_clumps() {
    let lean = |brush: BrushSnapshot, tilt: f32| clump_line(brush, |_| 0.2, [tilt, 0.], ToolKind::Pen);
    let mut widths = Vec::new();
    for (name, tilt) in [("upright", 0.), ("45", std::f32::consts::FRAC_PI_4), ("70", 1.22)] {
        let clumps = lean(clump_brush(5), tilt);
        keep(&format!("tilt-{name}-on"), || clumps.clone());
        keep(&format!("tilt-{name}-off"), || lean(clump_brush(0), tilt));
        let across = profile(&clumps, 200..312, true);
        let (first, last) = band(&across).unwrap();
        let painted = (first..=last).filter(|&y| across[y] > 0.5).count();
        widths.push((last - first, painted, tracks(&across)));
    }
    assert!(widths.windows(2).all(|pair| pair[1].1 > pair[0].1 && pair[1].0 >= pair[0].0),
        "leaning lays more of the brush down: {widths:?}");
    let even = profile(&lean(clump_brush(0), 0.), 200..312, true);
    let even = even.iter().filter(|&&share| share > 0.5).count();
    assert!(widths[0].1 * 2 < even && widths[2].1 >= widths[0].1 * 3,
        "an upright light touch lands only some clumps and leaning lands the rest: {widths:?} vs {even}");
}


#[test]
fn a_clump_that_has_not_landed_paints_nothing_at_any_angle() {
    let rows = |groups: u8, pressure: f32, twist: Option<f32>| {
        let mut brush = clump_brush(groups);
        brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().stagger = 1.;
        let input = Input { samples: 120, until: 120, cadence: 4, span_ns: 4_000_000, tool: ToolKind::Pen };
        let bytes = paint_at(brush, [512; 2], 1., input, false, |t| Pose { position: [106. + 300. * t, 256.], pressure, tilt: [0.; 2], twist });
        profile(&bytes, 200..312, true).iter().filter(|&&share| share > 0.5).count()
    };
    let mut shares = Vec::new();
    for twist in [None, Some(0.6), Some(1.1)] {
        for pressure in [0.15, 0.25] {
            shares.push((twist, pressure, rows(5, pressure, twist), rows(0, pressure, twist)));
        }
    }
    assert!(shares.iter().all(|&(.., clumped, even)| clumped * 5 <= even * 3), "only landed clumps paint: {shares:?}");
}

#[test]
fn a_clumped_lift_inside_one_page_paints_the_same_across_a_page_corner() {
    let lift = |groups: u8, end: [f32; 2], twist: f32, sense: f32| {
        let mut brush = clump_brush(groups);
        brush.diameter = 256.;
        brush.contact.as_mut().unwrap().paper = 0.;
        let (sin, cos) = twist.sin_cos();
        let travel = [0.25 * cos - sense * 0.968 * sin, 0.25 * sin + sense * 0.968 * cos];
        let input = Input { samples: 64, until: 64, cadence: 4, span_ns: 4_000_000, tool: ToolKind::Pen };
        paint_at(brush, [1024; 2], 1., input, false, |t| Pose {
            position: [end[0] - travel[0] * 256. * (1. - t), end[1] - travel[1] * 256. * (1. - t)],
            pressure: 0.55, tilt: [0.; 2], twist: Some(twist),
        })
    };
    for twist in [0., 0.5, 1.0, -0.7] {
        for sense in [1., -1.] {
            for groups in [0, 5] {
                let (corner, inside) = (lift(groups, [512., 512.], twist, sense), lift(groups, [384., 384.], twist, sense));
                keep(&format!("lift-{twist}-{sense}-{groups}-r5"), || corner.clone());
                let moved: Vec<(usize, usize)> = (128..1024)
                    .flat_map(|y| (128..1024).map(move |x| (x, y)))
                    .filter(|&(x, y)| {
                        let (a, b) = ((y * 1024 + x) * 4, ((y - 128) * 1024 + x - 128) * 4);
                        (0..3).any(|c| corner[a + c].abs_diff(inside[b + c]) > 8)
                    })
                    .collect();
                assert!(moved.is_empty(), "{groups} groups, twist {twist}, sense {sense}: a page corner changed {} pixels, first {:?}",
                    moved.len(), &moved[..moved.len().min(6)]);
            }
        }
    }
}

#[test]
fn a_clumped_tap_keeps_the_soft_edges_of_its_clumps_over_blank_and_painted_paper() {
    let tap = |groups: Option<u8>, under: bool| {
        let mut canvas = Canvas::new([512; 2], 1., false);
        let input = Input { samples: 20, until: 20, cadence: 4, span_ns: 4_000_000, tool: ToolKind::Pen };
        if under {
            let mut wide = default_brush(DefaultBrushPreset::GPen);
            wide.diameter = 320.;
            wide.opacity = 0.25;
            canvas.engine.set_brush(wide).unwrap();
            let line = Input { samples: 60, until: 60, ..input };
            canvas.stroke(line, |t| Pose { position: [40. + 432. * t, 256.], pressure: 1., tilt: [0.; 2], twist: None });
        }
        if let Some(groups) = groups {
            let mut brush = clump_brush(groups);
            brush.diameter = 256.;
            canvas.engine.set_brush(brush).unwrap();
            canvas.stroke(input, |_| Pose { position: [256.5, 256.], pressure: 0.55, tilt: [0.; 2], twist: None });
        }
        canvas.pixels()
    };
    let soft: Vec<usize> = [false, true].into_iter().map(|under| {
        let base = if under { tap(None, true) } else { vec![255; 512 * 512 * 4] };
        let (clumped, even) = (tap(Some(5), under), tap(Some(0), under));
        keep(if under { "tap-over-paint-r4" } else { "tap-over-blank-r4" }, || clumped.clone());
        (0..512 * 512)
            .filter(|&i| {
                let change = |bytes: &[u8]| (0..3).map(|c| (bytes[i * 4 + c] as f32 - base[i * 4 + c] as f32).abs()).sum::<f32>();
                let full = change(&even);
                full > 60. && (0.03..0.35).contains(&(change(&clumped) / full))
            })
            .count()
    }).collect();
    keep("reversal-r4", || {
        let input = Input { samples: 90, until: 90, cadence: 4, span_ns: 4_000_000, tool: ToolKind::Pen };
        paint_at(clump_brush(5), [512; 2], 1., input, false, |t| Pose {
            position: [106. + 300. * (1. - (2. * t.min(0.9) / 0.9 - 1.).abs()) * 0.5 + 150. * (t / 0.9).min(1.), 256.],
            pressure: 0.55, tilt: [0.; 2], twist: None,
        })
    });
    assert!(soft[0] > 65 && soft[1] > 45, "a clump's partly covered edge keeps part of its paint over blank and painted paper: {soft:?}");
}

fn clump_tap(stroke: u64, stagger: f32, groups: u8, pressure: f32) -> Vec<u8> {
    let mut canvas = Canvas::new([512; 2], 1., false);
    while canvas.engine.document().next_stroke_id().0 < stroke {
        canvas.engine.allocate_stroke_id();
    }
    let mut brush = clump_brush(groups);
    brush.diameter = 256.;
    brush.contact.as_mut().unwrap().bristles.as_mut().unwrap().stagger = stagger;
    canvas.engine.set_brush(brush).unwrap();
    let input = Input { samples: 20, until: 20, cadence: 4, span_ns: 4_000_000, tool: ToolKind::Pen };
    canvas.stroke(input, |_| Pose { position: [256., 256.], pressure, tilt: [0.; 2], twist: None });
    canvas.pixels()
}

fn linear_share(bytes: &[u8], full: &[u8], x: usize, y: usize) -> f32 {
    let linear = |value: u8| {
        let c = f32::from(value) / 255.;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let i = (y * 512 + x) * 4;
    (1. - linear(bytes[i])) / (1. - linear(full[i]))
}

#[test]
fn a_partly_covered_clump_pixel_keeps_its_share_of_a_tap() {
    let (clumped, even) = (clump_tap(1, 0., 5, 0.55), clump_tap(1, 0., 0, 0.55));
    let share = linear_share(&clumped, &even, 256, 228);
    assert!((share - 0.34649).abs() < 0.01, "the hair 27.5 px from the middle keeps 0.34649 of the paint, not {share}");
}

#[test]
fn a_stray_hair_fades_in_with_its_clump_as_the_clump_lands() {
    let pressures = [0.6348, 0.6350, 0.64, 0.66, 0.70, 0.76];
    let ink: Vec<u8> = pressures.iter().map(|&pressure| 255 - clump_tap(14, 1., 5, pressure)[(316 * 512 + 256) * 4]).collect();
    assert!(ink[0] == 0 && ink[1] <= 2 && ink[2] <= 8 && ink[5] > 120,
        "a stray hair arrives with its landing clump instead of all at once: {:?}", pressures.iter().zip(&ink).collect::<Vec<_>>());
}

fn stroke_gpu_ms(groups: u8) -> f32 {
    let mut brush = clump_brush(groups);
    brush.diameter = 1024.;
    let mut canvas = Canvas::new([2048, 1536], 1., false);
    canvas.engine.set_brush(brush).unwrap();
    canvas.engine.backend_mut().set_telemetry_enabled(true);
    let before = canvas.engine.backend().telemetry().gpu.count;
    let input = Input { samples: 240, until: 240, cadence: 4, span_ns: 4_166_667, tool: ToolKind::Pen };
    canvas.stroke(input, |t| Pose { position: [409.6 + 1228.8 * t, 768.], pressure: 1., tilt: [50f32.to_radians(), 0.], twist: None });
    for _ in 0..4 {
        canvas.time += 16_000_000;
        canvas.engine.render_frame_at(canvas.time).unwrap();
        canvas.engine.backend_mut().wait_idle().unwrap();
    }
    let telemetry = canvas.engine.backend().telemetry();
    let ordered = telemetry.gpu.ordered();
    let frames = (telemetry.gpu.count - before) as usize;
    assert!(telemetry.gpu_timestamps && frames > 60 && frames <= ordered.len(), "every frame of the stroke is timed: {frames}");
    ordered[ordered.len() - frames..].iter().sum()
}

#[test]
fn a_large_clumped_fan_costs_little_more_gpu_time_than_an_even_one() {
    let (mut even, mut clumped) = (f32::MAX, f32::MAX);
    for _ in 0..3 {
        even = even.min(stroke_gpu_ms(0));
        clumped = clumped.min(stroke_gpu_ms(5));
    }
    assert!(clumped <= 1.45 * even, "five clumps on a 1024 px fan took {clumped:.2} ms of GPU time against {even:.2} ms without");
}
