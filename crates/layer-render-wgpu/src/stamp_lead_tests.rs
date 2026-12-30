use crate::symmetry_tests::{canvas_of, guide_at, set_guide};
use crate::taper_tests::hold_frame_in_flight;
use layer_core::{BrushAccumulation, BrushSnapshot, DefaultBrushPreset, SymmetryMode, default_brush};
use layer_engine::{PenEvent, PenPhase, SampleFlags};

const EXTENT: [u32; 2] = [512, 256];
const FRAMES: u64 = 24;
const INTERVAL_NS: u64 = 16_666_668;

fn taken_back(brush: &BrushSnapshot, mirrored: bool, held: impl Fn(u64) -> bool) -> f64 {
    let mut canvas = canvas_of(EXTENT, true);
    set_guide(&mut canvas, mirrored.then(|| guide_at(128., SymmetryMode::Mirror, 2)));
    let (mut input, mut engine) = canvas;
    engine.set_brush(brush.clone()).unwrap();
    crate::taper_tests::ready_brush(&mut engine, brush);
    crate::taper_tests::settle(&mut engine);
    let (mut before, mut added, mut lost) = (Vec::new(), 0u64, 0u64);
    for frame in 0..FRAMES {
        let mut now = 0;
        for i in frame * 4..(frame + 1) * 4 {
            now = 1_000_000_000 + i * INTERVAL_NS / 4;
            let at = [150. + 3.5 * i as f32, 128. + 30. * (i as f32 * 0.03).sin()];
            input.push(PenEvent {
                timestamp_ns: now,
                pressure: 0.35,
                tilt_radians: [0.45, 0.35],
                ..crate::test_support::pen(i + 1, if i == 0 { PenPhase::Down } else { PenPhase::Move }, at,
                    SampleFlags(SampleFlags::PRIMARY.0 | SampleFlags::MEASURED_TILT.0))
            }).unwrap();
        }
        let in_flight = held(frame).then(|| hold_frame_in_flight(engine.backend_mut()));
        engine.render_frame_for(now, now + INTERVAL_NS).unwrap();
        drop(in_flight);
        engine.backend_mut().wait_idle().unwrap();
        engine.backend_mut().frame_pace = Default::default();
        let shown: Vec<u8> = engine.backend_mut().readback_srgb_rgba8().unwrap().as_chunks::<4>().0.iter().map(|pixel| pixel[3]).collect();
        for (before, shown) in before.iter().zip(&shown) {
            added += u64::from(shown.saturating_sub(*before));
            lost += u64::from(u8::saturating_sub(*before, *shown));
        }
        before = shown;
    }
    assert!(added > 100_000, "the stroke paints");
    lost as f64 / added as f64
}

#[test]
fn stamps_at_the_pen_stay_on_the_canvas_when_frames_wait_for_the_gpu() {
    use DefaultBrushPreset as P;
    for (preset, diameter, accumulation, second, mirrored) in [
        (P::BroadCharcoal, 90., BrushAccumulation::Max, false, false),
        (P::Airbrush, 60., BrushAccumulation::Flow, false, true),
        (P::Rake, 60., BrushAccumulation::Max, true, false),
    ] {
        let brush = BrushSnapshot { diameter, color_rgba_linear: [0., 0., 0., 1.], ..default_brush(preset) };
        assert_eq!((brush.rendering.accumulation, brush.active_second_brush().is_some()), (accumulation, second), "{preset:?}");
        let free = taken_back(&brush, mirrored, |_| false);
        for (name, held) in [("every second", (|frame| frame % 2 == 1) as fn(u64) -> bool), ("a run of", |frame| frame % 8 > 4)] {
            let waiting = taken_back(&brush, mirrored, |frame| frame > 2 && held(frame));
            assert!(waiting < free + 0.01, "{preset:?}, {name} frame waits: {:.1}% of the ink is taken back, {:.1}% when none does", 100. * waiting, 100. * free);
        }
    }
}
