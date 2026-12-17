use super::*;
use super::ordered_tip::{close, ordered, sample};

fn fixed(mode: GrainBlendMode, depth: f32) -> DabStyle {
    let mut style = ordered(BrushAccumulation::Flow);
    style.grain = Some(BrushGrain {
        placement: GrainPlacement::PerStroke, depth, scale: 1., mode,
        texture: Some(AssetId::from("test:fixed")), ..Default::default()
    });
    style
}

fn alpha(style: DabStyle, weights: &[f32], value: u8) -> f32 {
    let dabs: Vec<_> = weights.iter().map(|&w| {
        let mut d = make_dab([32.5; 2], 16., [1.; 4], w, 1.);
        d.material[0] = style.grain.as_ref().unwrap().depth;
        d
    }).collect();
    let id = style.grain.as_ref().unwrap().texture.clone().unwrap();
    let pixels = sample(style, &dabs, Some((&id, 256, &vec![value; 65536])));
    pixel_at(&pixels, 64, 32, 32)[3]
}

#[test]
fn fixed_has_zero_start_and_uses_source_width() {
    let mut style = fixed(GrainBlendMode::Multiply, 1.);
    style.grain.as_mut().unwrap().offset_jitter = true;
    let (tile, _, level) = stroke_grain_transform(&style, crate::paper::Grain::FLAT,
        [256, 256], Some(339));
    close(tile[0], 256. / std::f32::consts::SQRT_2);
    close(tile[1], tile[0]);
    close(tile[2], 0.);
    close(tile[3], 0.);
    close(level, 0.5);
}

#[test]
fn fixed_once_after_overlap() {
    let style = fixed(GrainBlendMode::Multiply, 1.);
    close(alpha(style, &[0.5, 0.5], 85), 0.25);
}

#[test]
fn moving_before_overlap() {
    let mut style = fixed(GrainBlendMode::Multiply, 1.);
    style.grain.as_mut().unwrap().placement = GrainPlacement::Moving;
    close(alpha(style, &[0.5, 0.5], 85), 11. / 36.);
}

#[test]
fn positive_contrast_has_linear_gain() {
    let mut style = fixed(GrainBlendMode::Multiply, 1.);
    let g = style.grain.as_mut().unwrap();
    g.contrast = 0.75;
    g.brightness = 0.1;
    close(alpha(style, &[1.], 85), 0.6 - 1.75 / 6.);
}

#[test]
fn height_uses_depth_in_the_intercept() {
    let style = fixed(GrainBlendMode::Height, 0.05);
    close(alpha(style, &[1.], 85), 0.6 - 1. / 3.);
}

#[test]
fn linear_height_keeps_the_upper_branch() {
    let style = fixed(GrainBlendMode::LinearHeight, 0.05);
    close(alpha(style, &[1.], 85), 0.4);
}

#[test]
fn low_coverage_rise_is_limited() {
    let style = fixed(GrainBlendMode::Overlay, 1.);
    let a = 1. / 255.;
    let actual = alpha(style, &[a], 255);
    assert!((actual - 1.25 * a).abs() < 0.00025, "{actual}");
}
