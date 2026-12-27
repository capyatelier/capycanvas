use crate::{
    AssetId, BrushSecond, BrushSnapshot, BrushTip, CONTACT_BRUSH_PRESETS, InputFilter,
    SecondBrushJoin, StrokeTool, TipSecondColor, default_brush,
};

fn enabled(join: SecondBrushJoin) -> BrushSecond {
    let mut second = BrushSecond { join, ..Default::default() };
    second.brush.tip = BrushTip::Mask(AssetId::from("test:second"));
    second
}

fn stamp_with(second: BrushSecond) -> BrushSnapshot {
    BrushSnapshot { second_brush: Some(second), ..Default::default() }
}

fn second_color() -> TipSecondColor {
    TipSecondColor { tip: BrushTip::Mask(AssetId::from("test:color")), strength: 0.8 }
}

#[test]
fn a_second_brush_reads_unknown_joins_aliases_and_absence_as_defaults() {
    let read: BrushSecond = serde_json::from_str(r#"{"join":"Sideways","size_ratio":2.0,"glow":3}"#).unwrap();
    assert_eq!(read, BrushSecond { size_ratio: 2.0, ..Default::default() });
    let alias: BrushSecond = serde_json::from_str(r#"{"join":"LinearHeight"}"#).unwrap();
    assert_eq!(alias.join, SecondBrushJoin::Wash);
    assert_eq!(SecondBrushJoin::Wash.version(), 1);
    for (code, word, join) in [
        (17, "linear_height", SecondBrushJoin::LinearHeight),
        (18, "linear_light", SecondBrushJoin::LinearLight),
    ] {
        let parsed: BrushSecond = serde_json::from_str(&format!(r#"{{"join":"{word}"}}"#)).unwrap();
        assert_eq!(parsed.join, join, "{word}");
        assert_eq!(serde_json::to_value(join).unwrap(), word);
        assert_eq!(SecondBrushJoin::from_code(code), Some(join));
        assert_eq!(join.version(), 2, "{word}");
    }
    for join in ["Lightness", "Height", "Gloss", "Subtract"] {
        let mut saved = serde_json::to_value(stamp_with(enabled(SecondBrushJoin::Multiply))).unwrap();
        saved["second_brush"]["join"] = join.into();
        let brush: BrushSnapshot = serde_json::from_value(saved).unwrap();
        assert_eq!(brush.second_brush, Some(enabled(SecondBrushJoin::Off)), "{join}");
        assert!(brush.validate().is_ok() && brush.active_second_brush().is_none(), "{join}");
    }
    let mut saved = serde_json::to_value(BrushSnapshot::default()).unwrap();
    saved.as_object_mut().unwrap().remove("second_brush");
    assert_eq!(serde_json::from_value::<BrushSnapshot>(saved).unwrap().second_brush, None);
    for join in SecondBrushJoin::ALL {
        let round = stamp_with(enabled(join));
        assert_eq!(serde_json::from_value::<BrushSnapshot>(serde_json::to_value(&round).unwrap()).unwrap(), round);
    }
}

#[test]
fn a_second_brush_and_second_color_validate_limits_and_refuse_stamp_wet_edge() {
    assert!(stamp_with(enabled(SecondBrushJoin::Multiply)).validate().is_ok());
    assert!(stamp_with(BrushSecond { join: SecondBrushJoin::Multiply, ..Default::default() }).validate().is_ok());
    let broken: [fn(&mut BrushSecond); 10] = [
        |s| s.strength = 1.5,
        |s| s.size_ratio = -0.1,
        |s| s.size_ratio = f64::NAN,
        |s| s.size_offset = f64::INFINITY,
        |s| s.brush.spacing = 0.0,
        |s| s.brush.aspect = 0.0,
        |s| s.brush.shape.count = 0,
        |s| s.brush.tip = BrushTip::Masks { assets: std::sync::Arc::from([]), order: Default::default() },
        |s| s.brush.second_brush = Some(BrushSecond::default()),
        |s| s.brush.second_color = Some(second_color()),
    ];
    for (index, break_it) in broken.iter().enumerate() {
        let mut second = enabled(SecondBrushJoin::Multiply);
        break_it(&mut second);
        assert!(stamp_with(second).validate().is_err(), "case {index} validated");
    }
    let mut stamp_wet = enabled(SecondBrushJoin::Multiply);
    stamp_wet.brush.rendering.wet_edge = 0.5;
    assert!(stamp_with(stamp_wet.clone()).validate().is_err());
    let mut ordered = stamp_with(stamp_wet);
    ordered.stabilization.filter = InputFilter::Ordered;
    assert!(ordered.validate().is_ok());
    assert!(BrushSnapshot { second_color: Some(TipSecondColor::default()), ..Default::default() }.validate().is_err());
    assert!(BrushSnapshot { second_color: Some(second_color()), ..Default::default() }.validate().is_ok());
}

#[test]
fn stamp_dry_and_wet_brushes_activate_second_brush_and_can_combine_with_second_color() {
    assert!(stamp_with(enabled(SecondBrushJoin::Multiply)).active_second_brush().is_some());
    assert!(stamp_with(enabled(SecondBrushJoin::Off)).active_second_brush().is_none());
    assert!(stamp_with(BrushSecond { strength: 0.0, ..enabled(SecondBrushJoin::Multiply) }).active_second_brush().is_none());
    for join in SecondBrushJoin::ACTIVE {
        let mut wet = stamp_with(enabled(join));
        wet.wet_mix.pull = 0.5;
        wet.second_color = Some(second_color());
        assert!(wet.active_second_brush().is_some(), "{join:?}");
        assert!(wet.active_second_color().is_some(), "{join:?}");
        assert!(wet.second_brush_for(StrokeTool::Eraser, false).is_some());
        assert!(wet.second_color_for(StrokeTool::Eraser, false).is_none());
        assert!(wet.second_brush_for(StrokeTool::Brush, true).is_none());
        assert!(wet.second_color_for(StrokeTool::Brush, true).is_none());
    }
    let ink = BrushSnapshot { second_brush: Some(enabled(SecondBrushJoin::Multiply)), ..default_brush(CONTACT_BRUSH_PRESETS[0]) };
    assert!(ink.active_second_brush().is_none());
}

#[test]
fn only_normal_widens_conservative_radius_and_size_map_uses_binary64() {
    let plain = BrushSnapshot::default().conservative_radius();
    let mut wide = enabled(SecondBrushJoin::Normal);
    wide.size_ratio = 3.0;
    wide.brush.path.jitter_across = 4.0;
    assert!(stamp_with(wide.clone()).conservative_radius() > plain * 4.0);
    for join in SecondBrushJoin::ALL.into_iter().filter(|&j| j != SecondBrushJoin::Normal) {
        let mut other = wide.clone();
        other.join = join;
        assert_eq!(stamp_with(other).conservative_radius(), plain, "{join:?}");
    }
    let affine = BrushSecond { size_ratio: 100.0, size_offset: -32_768.0, ..Default::default() };
    let expected = (-32_768.0 + 100.0 * f64::from(327.681_f32)) as f32;
    assert_eq!(affine.resolved_diameter(327.681), expected);
    assert!((affine.resolved_diameter(327.681) - 0.1).abs() < 5e-5);
    let saved = BrushSecond { size_ratio: 100.0, size_offset: -32_768.0, main_size: Some(327.6801), ..Default::default() };
    assert_eq!(saved.resolved_diameter(327.6801_f64 as f32), 0.01);
    assert_eq!(saved.resolved_diameter(328.0), 32.0);
    let fixed = BrushSecond { size_ratio: 0.0, size_offset: 16.0, ..Default::default() };
    assert_eq!(fixed.resolved_diameter(80.0), 16.0);
    assert_eq!(fixed.resolved_diameter(200.0), 16.0);

    let mut scaled = enabled(SecondBrushJoin::Normal);
    scaled.brush.flow = 0.6;
    scaled.main_flow = Some(0.8);
    assert_eq!(scaled.resolved_flow(0.8), 0.6);
    assert!((scaled.resolved_flow(0.4) - 0.3).abs() < 1e-6);
    assert_eq!(scaled.resolved_flow(0.0), 0.0);
    scaled.main_flow = Some(0.4);
    assert_eq!(scaled.resolved_flow(1.0), 1.0);
    for join in SecondBrushJoin::ALL.into_iter().filter(|j| !j.paints_outside_main()) {
        let other = BrushSecond { join, ..scaled.clone() };
        assert_eq!(other.resolved_flow(0.2), 0.6, "{join:?}");
    }
    assert!(serde_json::to_value(&scaled).unwrap().get("main_flow").is_none());
}
