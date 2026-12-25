use crate::{BrushSecondTip, BrushSnapshot, BrushTip, SecondTipMode, AssetId, CONTACT_BRUSH_PRESETS, default_brush};

fn enabled(mode: SecondTipMode) -> BrushSecondTip {
    BrushSecondTip { mode, tip: BrushTip::Mask(AssetId::from("test:second")), ..Default::default() }
}

fn stamp_with(second: BrushSecondTip) -> BrushSnapshot {
    BrushSnapshot { second_tip: Some(second), ..Default::default() }
}

#[test]
fn a_second_tip_reads_unknown_modes_fields_and_absence_as_defaults() {
    let read: BrushSecondTip = serde_json::from_str(r#"{"mode":"Sideways","size":2.0,"glow":3}"#).unwrap();
    assert_eq!(read, BrushSecondTip { size: 2.0, ..Default::default() });
    for mode in ["Lightness", "Height", "Gloss"] {
        let mut saved = serde_json::to_value(stamp_with(enabled(SecondTipMode::Multiply))).unwrap();
        saved["second_tip"]["mode"] = mode.into();
        let brush: BrushSnapshot = serde_json::from_value(saved).unwrap();
        assert_eq!(brush.second_tip, Some(enabled(SecondTipMode::Off)), "{mode}");
        assert!(brush.validate().is_ok() && brush.active_second_tip().is_none(), "{mode}");
    }
    let mut saved = serde_json::to_value(BrushSnapshot::default()).unwrap();
    saved.as_object_mut().unwrap().remove("second_tip");
    assert_eq!(serde_json::from_value::<BrushSnapshot>(saved).unwrap().second_tip, None);
    let round = stamp_with(enabled(SecondTipMode::LinearHeight));
    assert_eq!(serde_json::from_value::<BrushSnapshot>(serde_json::to_value(&round).unwrap()).unwrap(), round);
}

#[test]
fn a_second_tip_outside_its_ranges_is_refused() {
    assert!(stamp_with(enabled(SecondTipMode::Multiply)).validate().is_ok());
    assert!(stamp_with(BrushSecondTip { mode: SecondTipMode::Multiply, ..Default::default() }).validate().is_ok());
    let broken: [fn(&mut BrushSecondTip); 12] = [
        |s| s.strength = 1.5,
        |s| s.size = 0.01,
        |s| s.spacing = 0.0,
        |s| s.roundness = 0.0,
        |s| s.angle = 4.0,
        |s| s.follow = -0.1,
        |s| s.rotation_jitter = 2.0,
        |s| s.scatter_along = 17.0,
        |s| s.scatter_across = f32::NAN,
        |s| s.count = 0,
        |s| s.count = 17,
        |s| s.tip = BrushTip::Masks { assets: std::sync::Arc::from([]), order: Default::default() },
    ];
    for (index, break_it) in broken.iter().enumerate() {
        let mut second = enabled(SecondTipMode::Multiply);
        break_it(&mut second);
        assert!(stamp_with(second).validate().is_err(), "case {index} validated");
    }
    assert!(stamp_with(BrushSecondTip { mode: SecondTipMode::Color, ..Default::default() }).validate().is_err(), "Color needs an image");
}

#[test]
fn only_an_enabled_stamp_paints_its_second_tip_and_only_wet_paint_loads_two_colours() {
    assert!(stamp_with(enabled(SecondTipMode::Multiply)).active_second_tip().is_some());
    assert!(stamp_with(enabled(SecondTipMode::Off)).active_second_tip().is_none());
    assert!(stamp_with(BrushSecondTip { strength: 0.0, ..enabled(SecondTipMode::Multiply) }).active_second_tip().is_none());
    for mode in SecondTipMode::ALL.into_iter().filter(|mode| *mode != SecondTipMode::Off) {
        let mut wet = stamp_with(enabled(mode));
        wet.wet_mix.pull = 0.5;
        assert_eq!(wet.active_second_tip().is_some(), mode == SecondTipMode::Color, "{mode:?}");
        assert_eq!(stamp_with(enabled(mode)).active_second_tip().is_some(), mode != SecondTipMode::Color, "dry {mode:?}");
    }
    let ink = BrushSnapshot { second_tip: Some(enabled(SecondTipMode::Multiply)), ..default_brush(CONTACT_BRUSH_PRESETS[0]) };
    assert!(ink.active_second_tip().is_none());
}

#[test]
fn a_wide_scattered_second_tip_widens_the_brush_reach() {
    let plain = BrushSnapshot::default().conservative_radius();
    let wide = BrushSecondTip { size: 3.0, scatter_across: 4.0, ..enabled(SecondTipMode::Multiply) };
    assert!(stamp_with(wide.clone()).conservative_radius() > plain * 4.0);
    assert_eq!(stamp_with(BrushSecondTip { mode: SecondTipMode::Off, ..wide.clone() }).conservative_radius(), plain);
    assert_eq!(stamp_with(BrushSecondTip { mode: SecondTipMode::Color, ..wide }).conservative_radius(), plain, "a tip-locked colour image stays inside the first tip");
}
