use super::procreate_brush;
use layer_core::{BrushBlendMode, StrokeTool};
use layer_render::DabStyle;

fn style(fields: Vec<(&'static str, f64)>) -> DabStyle {
    let b = procreate_brush(fields).to_snapshot().unwrap();
    DabStyle::for_brush(&b, StrokeTool::Brush)
}

#[test]
fn extended_blend_precedence_and_rounding() {
    let settings = vec![("blendMode", 1.), ("extendedBlend", 2.), ("extendedBlend2", 17.5)];
    assert_eq!(style(settings).rendering.blend_mode, BrushBlendMode::Behind);
    assert_eq!(style(vec![("extendedBlend2", 99.), ("blendMode", 1.)]).rendering.blend_mode,
        BrushBlendMode::Normal);
}

#[test]
fn shade_and_luma_comparisons_remain_distinct() {
    let mode = |id| style(vec![("extendedBlend2", id)]).rendering.blend_mode;
    let ids = [0., 4., 19., 24., 25., 34.];
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i+1..] {
            assert_ne!(mode(*a), mode(*b), "ids {a} and {b}");
        }
    }
}

#[test]
fn burnt_edge_blend_is_separate() {
    let edge = |id| style(vec![("burntEdgesAmount", 0.75), ("burntEdgesBlendMode", 1.),
        ("burntEdgesBlendModeExtended", id), ("extendedBlend2", 2.)]);
    let a = edge(1.);
    let b = edge(11.);
    assert_eq!(a.rendering.blend_mode, BrushBlendMode::Screen);
    assert_eq!(a.rendering.blend_mode, b.rendering.blend_mode);
    assert!(a != b);
}

#[test]
fn gamma_and_recursion_survive_style_creation() {
    let a = style(vec![("renderingRecursiveMixing", 1.)]);
    assert!(a != style(vec![]));
    assert!(style(vec![("blendGammaCorrect", 1.)]) != style(vec![]));
}
