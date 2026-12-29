use super::*;
use crate::layer_tests::placement::{occurrence_id, set_source};
use crate::taper_tests::{engine, ready_brush};
use crate::test_support::pen;
use layer_engine::{PenPhase, SampleFlags};

const EXTENT: [u32; 2] = [2560, 1440];

#[test]
fn a_first_stamp_stays_in_view_while_the_pen_rests_and_earlier_frames_still_draw() {
    for (preset, diameter, on_mask) in [(DefaultBrushPreset::PastelStipple, 512., false), (DefaultBrushPreset::Airbrush, 2000., true)] {
        let mut document = paint_document(EXTENT, "resting pen");
        if on_mask {
            set_source(&mut document, layer_core::color::source::rgba8_source(EXTENT, |_, _| [40, 40, 40, 255]));
            let mut mask = reveal_all(EXTENT, [0; 2]);
            mask.source.default_coverage = 0.;
            set_mask(&mut document, mask);
        }
        let select = document.select_occurrence_edit(occurrence_id(&document)).unwrap();
        document.apply(select).unwrap();
        if on_mask {
            let mask = Some(SourceTarget::Coverage(mask_snapshot(&document).target));
            document.apply(layer_core::Edit::Working(layer_core::WorkingState { target: mask, ..document.working.clone() })).unwrap();
        }
        let brush = layer_core::BrushSnapshot { diameter, ..default_brush(preset) };
        let (mut input, mut engine) = engine(document, brush.clone(), EXTENT, true);
        let compilation = engine.backend().compilation.clone();
        engine.backend_mut().startup = Some(crate::startup::Startup::new(compilation).unwrap());
        ready_brush(&mut engine, &brush);
        let blank = engine.backend_mut().readback_srgb_rgba8().unwrap();

        let down = pen(1, PenPhase::Down, [1280., 690.], SampleFlags::PRIMARY);
        input.push(down).unwrap();
        engine.render_frame_at(down.timestamp_ns).unwrap();
        let shown = engine.backend_mut().readback_srgb_rgba8().unwrap();
        assert!(shown != blank, "{preset:?}: the first stamp must show");
        let stamp = engine.backend().stamp.active.as_ref().unwrap();
        let slots = stamp.preview_slots.len() + field_slot_count(&stamp.preview_fields);
        assert!(2 * slots > preview_max_slots(&engine.backend().device, stamp.storage) as usize, "{preset:?}: two frames' stamps must not fit the pool together");

        let (drawn, drawing) = std::sync::mpsc::channel::<()>();
        engine.backend().device.retirement_handle().run(move || { let _ = drawing.recv_timeout(crate::READBACK_TIMEOUT); });
        let resting: Vec<bool> = (1..=4).map(|frame| {
            engine.render_frame_at(down.timestamp_ns + frame * 16_000_000).unwrap();
            engine.backend().stamp.has_preview()
        }).collect();
        drop(drawn);
        assert_eq!(resting, [true; 4], "{preset:?}: the resting stamp must be in every frame");
        assert!(engine.backend_mut().readback_srgb_rgba8().unwrap() == shown, "{preset:?}: the resting stamp changed");
    }
}
