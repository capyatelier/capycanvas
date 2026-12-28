use crate::surface_policy::SurfacePointerKind;
use ctk::EdgeInsets;
use ctk_runtime::state::DisplayRotation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayoutPublishKey {
    physical: [u32; 2],
    scale_bits: u64,
    rotation: Option<DisplayRotation>,
    safe_area_bits: [u32; 4],
    keyboard_bits: [u32; 4],
}

impl LayoutPublishKey {
    pub(crate) fn new(
        physical: [u32; 2],
        scale: f64,
        rotation: Option<DisplayRotation>,
        safe_area: EdgeInsets,
        keyboard: EdgeInsets,
    ) -> Self {
        let bits = |value: f32| if value == 0.0 { 0.0f32.to_bits() } else { value.to_bits() };
        let edges = |insets: EdgeInsets| [insets.top, insets.right, insets.bottom, insets.left].map(bits);
        Self {
            physical,
            scale_bits: (scale + 0.0).to_bits(),
            rotation,
            safe_area_bits: edges(safe_area),
            keyboard_bits: edges(keyboard),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VisualViewport { pub(crate) offset_top: f64, pub(crate) height: f64, pub(crate) scale: f64 }

pub(crate) fn visible_bottom(canvas_bottom: f64, viewport: Option<VisualViewport>) -> f64 {
    match viewport {
        Some(VisualViewport { offset_top, height, scale }) if (scale - 1.0).abs() < 0.01 => offset_top + height,
        _ => canvas_bottom,
    }
}

pub(crate) fn keyboard_inset(canvas_bottom: f64, viewport: Option<VisualViewport>) -> EdgeInsets {
    EdgeInsets { bottom: (canvas_bottom - visible_bottom(canvas_bottom, viewport)).round().max(0.0) as f32, ..EdgeInsets::default() }
}

pub(crate) fn opens_a_virtual_keyboard(pointer_down_kind: SurfacePointerKind) -> bool {
    pointer_down_kind != SurfacePointerKind::Mouse
}

pub(crate) fn pin_holds(pinned_width: f64, focused: bool, width: f64, visible_below_canvas: f64) -> bool {
    (pinned_width - width).abs() < 0.5 && (focused || visible_below_canvas.abs() >= 0.5)
}

pub(crate) fn should_publish_layout(
    published: Option<LayoutPublishKey>,
    next: LayoutPublishKey,
    force: bool,
) -> bool {
    force || published != Some(next)
}

pub(crate) fn resolved_rotation(
    published: Option<LayoutPublishKey>,
    physical: [u32; 2],
    sampled: Option<(DisplayRotation, bool)>,
) -> Option<DisplayRotation> {
    let prev = published.and_then(|key| key.rotation);
    let Some((next, screen_landscape)) = sampled else { return prev };
    let Some(published) = published else { return Some(next) };
    let odd_turn = prev.is_some_and(|p| !next.quarter_turns().abs_diff(p.quarter_turns()).is_multiple_of(2));
    let shape_disagrees = physical[0] != physical[1] && (physical[0] > physical[1]) != screen_landscape;
    if odd_turn && physical == published.physical && shape_disagrees { prev } else { Some(next) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SafeAreaSide {
    Top,
    Right,
    Bottom,
    Left,
}

impl SafeAreaSide {
    pub(crate) const fn css_env(self) -> &'static str {
        match self {
            Self::Top => "env(safe-area-inset-top, 0px)",
            Self::Right => "env(safe-area-inset-right, 0px)",
            Self::Bottom => "env(safe-area-inset-bottom, 0px)",
            Self::Left => "env(safe-area-inset-left, 0px)",
        }
    }

    fn inset_mut(self, insets: &mut EdgeInsets) -> &mut f32 {
        match self {
            Self::Top => &mut insets.top,
            Self::Right => &mut insets.right,
            Self::Bottom => &mut insets.bottom,
            Self::Left => &mut insets.left,
        }
    }
}

pub(crate) const SAFE_AREA_PROBES: [(SafeAreaSide, SafeAreaSide); 2] = [
    (SafeAreaSide::Left, SafeAreaSide::Top),
    (SafeAreaSide::Right, SafeAreaSide::Bottom),
];

pub(crate) fn safe_area_probe_styles(
    (width_side, height_side): (SafeAreaSide, SafeAreaSide),
) -> [(&'static str, &'static str); 10] {
    [
        ("position", "absolute"),
        ("left", "0"),
        ("top", "0"),
        ("padding", "0"),
        ("border", "0"),
        ("margin", "0"),
        ("visibility", "hidden"),
        ("pointer-events", "none"),
        ("width", width_side.css_env()),
        ("height", height_side.css_env()),
    ]
}

pub(crate) fn insets_from_probe_sizes(sizes: [[f32; 2]; 2]) -> EdgeInsets {
    let mut insets = EdgeInsets::default();
    for ((width_side, height_side), [width, height]) in SAFE_AREA_PROBES.into_iter().zip(sizes) {
        *width_side.inset_mut(&mut insets) = width;
        *height_side.inset_mut(&mut insets) = height;
    }
    insets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval_css_env(value: &str, insets: EdgeInsets) -> f32 {
        match value {
            "0" | "0px" => 0.0,
            "env(safe-area-inset-top)" | "env(safe-area-inset-top, 0px)" => insets.top,
            "env(safe-area-inset-right)" | "env(safe-area-inset-right, 0px)" => insets.right,
            "env(safe-area-inset-bottom)" | "env(safe-area-inset-bottom, 0px)" => insets.bottom,
            "env(safe-area-inset-left)" | "env(safe-area-inset-left, 0px)" => insets.left,
            other => panic!("unexpected probe css value: {other}"),
        }
    }

    fn observed_probe_sizes(insets: EdgeInsets) -> [[f32; 2]; 2] {
        SAFE_AREA_PROBES.map(|sides| {
            let styles = safe_area_probe_styles(sides);
            let prop = |name: &str| {
                styles
                    .iter()
                    .find_map(|(key, value)| (*key == name).then_some(*value))
                    .map_or(0.0, |value| eval_css_env(value, insets))
            };
            [prop("width"), prop("height")]
        })
    }

    #[test]
    fn safe_area_swap_at_equal_size_scale_and_rotation_republishes() {
        let physical = [2280, 1080];
        let scale = 2.625;
        let rotation = Some(DisplayRotation::R270);
        let left_cutout = EdgeInsets { left: 30.0, ..EdgeInsets::default() };
        let right_cutout = EdgeInsets { right: 30.0, ..EdgeInsets::default() };
        let top_cutout = EdgeInsets { top: 24.0, ..EdgeInsets::default() };
        let negative_zero = EdgeInsets { left: 30.0, right: -0.0, top: -0.0, bottom: -0.0 };

        let no_keyboard = EdgeInsets::default();
        let first = LayoutPublishKey::new(physical, scale, rotation, left_cutout, no_keyboard);
        let swapped = LayoutPublishKey::new(physical, scale, rotation, right_cutout, no_keyboard);
        let top_only = LayoutPublishKey::new(physical, scale, rotation, top_cutout, no_keyboard);
        let same_signed_zero = LayoutPublishKey::new(physical, scale, rotation, negative_zero, no_keyboard);

        assert!(should_publish_layout(None, first, false));
        assert!(!should_publish_layout(Some(first), first, false));
        assert!(!should_publish_layout(Some(first), same_signed_zero, false));
        assert!(should_publish_layout(Some(first), first, true));
        assert!(
            should_publish_layout(Some(first), swapped, false),
            "moving safe-area insets from left to right must republish even when size, scale and rotation match"
        );
        assert!(should_publish_layout(Some(swapped), top_only, false));
    }

    #[test]
    fn the_keyboard_inset_is_how_far_the_visual_viewport_ends_above_the_pinned_canvas() {
        let viewport = |offset_top, height, scale| Some(VisualViewport { offset_top, height, scale });
        let cases = [
            ("toolbar shown, portrait", 674.3, 400.8, 400.0, 273.0),
            ("toolbar shown, landscape", 275.4, 110.9, 110.1, 164.0),
            ("toolbar hidden, portrait", 730.3, 400.8, 400.0, 329.0),
            ("toolbar hidden, landscape", 331.4, 110.9, 110.1, 220.0),
            ("address bar at the bottom keeps its strip above the keyboard, portrait", 681.1, 427.4, 427.4, 254.0),
            ("address bar at the bottom keeps its strip above the keyboard, landscape", 282.3, 137.5, 137.5, 145.0),
            ("no keyboard", 674.3, 674.3, 674.3, 0.0),
            ("sub-pixel rounding", 891.0, 890.6, 891.0, 0.0),
        ];
        for (name, canvas_bottom, visible, covered_from, expected) in cases {
            let inset = keyboard_inset(canvas_bottom, viewport(0.0, visible, 1.0)).bottom;
            assert_eq!(inset, expected, "{name}");
            assert!(canvas_bottom - f64::from(inset) >= covered_from - 0.5, "{name}: the inset must end on or below what covers the canvas");
        }
        assert_eq!(keyboard_inset(891.0, viewport(120.0, 471.0, 1.0)).bottom, 300.0, "a visual viewport panned above the keyboard");
        assert_eq!(keyboard_inset(891.0, viewport(0.0, 445.5, 2.0)).bottom, 0.0, "pinch zoom is not a keyboard");
        assert_eq!(keyboard_inset(891.0, None).bottom, 0.0, "no visual viewport");
    }

    #[test]
    fn a_keyboard_opening_while_the_canvas_is_pinned_keeps_its_size_until_the_keyboard_is_gone() {
        let open = visible_bottom(674.3, Some(VisualViewport { offset_top: 0.0, height: 400.8, scale: 1.0 })) - 674.3;
        assert!(pin_holds(411.4, true, 411.4, open), "the keyboard opening keeps the canvas size");
        assert!(pin_holds(411.4, false, 411.4, open), "the canvas keeps its size while the keyboard hides");
        assert!(!pin_holds(411.4, false, 411.4, 0.3), "the pin lets go once the keyboard is gone");
        assert!(!pin_holds(411.4, true, 869.0, open), "rotating lets the canvas resize");
        let hiding_url_strip = visible_bottom(681.1, Some(VisualViewport { offset_top: 0.0, height: 710.1, scale: 1.0 })) - 681.1;
        assert!(pin_holds(411.4, false, 411.4, hiding_url_strip), "a page Chrome lays out taller while the keyboard hides keeps the canvas size");
    }

    #[test]
    fn a_field_focused_by_mouse_leaves_the_canvas_free_so_a_shorter_window_is_no_keyboard() {
        assert!(opens_a_virtual_keyboard(SurfacePointerKind::Touch) && opens_a_virtual_keyboard(SurfacePointerKind::Pen));
        assert!(!opens_a_virtual_keyboard(SurfacePointerKind::Mouse), "a mouse press opens no virtual keyboard, so the canvas is not pinned");
        let shorter = Some(VisualViewport { offset_top: 0.0, height: 600.0, scale: 1.0 });
        assert_eq!(keyboard_inset(600.0, shorter).bottom, 0.0, "an unpinned canvas follows a window made shorter, so nothing reads as a keyboard");
    }

    #[test]
    fn keyboard_showing_and_hiding_at_equal_size_republishes() {
        let (physical, scale, rotation) = ([1080, 2340], 2.625, Some(DisplayRotation::R0));
        let safe_area = EdgeInsets { top: 24.0, ..EdgeInsets::default() };
        let hidden = LayoutPublishKey::new(physical, scale, rotation, safe_area, EdgeInsets::default());
        let shown = LayoutPublishKey::new(physical, scale, rotation, safe_area, EdgeInsets { bottom: 300.0, ..EdgeInsets::default() });
        let signed_zero = LayoutPublishKey::new(physical, scale, rotation, safe_area, EdgeInsets { bottom: -0.0, ..EdgeInsets::default() });
        assert!(should_publish_layout(Some(hidden), shown, false), "the keyboard rising must republish");
        assert!(!should_publish_layout(Some(shown), shown, false));
        assert!(should_publish_layout(Some(shown), hidden, false), "the keyboard hiding must republish");
        assert!(!should_publish_layout(Some(hidden), signed_zero, false));
    }

    #[test]
    fn safe_area_probes_change_observed_size_when_insets_swap_sides() {
        let left_cutout = EdgeInsets { left: 30.0, ..EdgeInsets::default() };
        let right_cutout = EdgeInsets { right: 30.0, ..EdgeInsets::default() };
        let top_cutout = EdgeInsets { top: 24.0, ..EdgeInsets::default() };
        let bottom_cutout = EdgeInsets { bottom: 24.0, ..EdgeInsets::default() };
        let four_sided = EdgeInsets { top: 24.0, right: 12.0, bottom: 18.0, left: 30.0 };

        let left_sizes = observed_probe_sizes(left_cutout);
        let right_sizes = observed_probe_sizes(right_cutout);

        assert_ne!(
            left_sizes, right_sizes,
            "swapping left 30 / right 0 to left 0 / right 30 must change observed probe sizes"
        );
        assert_eq!(left_sizes, [[30.0, 0.0], [0.0, 0.0]]);
        assert_eq!(right_sizes, [[0.0, 0.0], [30.0, 0.0]]);
        assert_ne!(observed_probe_sizes(top_cutout), observed_probe_sizes(bottom_cutout));

        for insets in [left_cutout, right_cutout, top_cutout, bottom_cutout, four_sided] {
            assert_eq!(insets_from_probe_sizes(observed_probe_sizes(insets)), insets);
        }
    }

    #[test]
    fn resolved_rotation_keeps_angle_paired_with_window_size_across_turn_sequences() {
        let land = [2559, 1243];
        let port = [1600, 2202];
        let square = [1000, 1000];
        let narrow = [1200, 1243];
        let no_insets = EdgeInsets::default();
        let make_key = |physical, rotation| LayoutPublishKey::new(physical, 2.125, rotation, no_insets, no_insets);
        type Initial = Option<([u32; 2], Option<DisplayRotation>)>;
        type Step = ([u32; 2], Option<(DisplayRotation, bool)>, Option<DisplayRotation>, bool);
        let run = |name: &str, initial: Initial, steps: &[Step]| {
            let mut published = initial.map(|(size, rot)| make_key(size, rot));
            for (index, &(size, sampled, want_rot, want_publish)) in steps.iter().enumerate() {
                let got_rot = resolved_rotation(published, size, sampled);
                assert_eq!(got_rot, want_rot, "{name} step {index}: size={size:?} sampled={sampled:?}");
                let next = make_key(size, got_rot);
                let publishes = should_publish_layout(published, next, false);
                assert_eq!(publishes, want_publish, "{name} step {index}: publish mismatch size={size:?} sampled={sampled:?}");
                if publishes {
                    published = Some(next);
                }
            }
        };

        let cases: &[(&str, Initial, &[Step])] = &[
            (
                "angle first then size (landscape to portrait)",
                Some((land, Some(DisplayRotation::R90))),
                &[
                    (land, Some((DisplayRotation::R0, false)), Some(DisplayRotation::R90), false),
                    (port, Some((DisplayRotation::R0, false)), Some(DisplayRotation::R0), true),
                ],
            ),
            (
                "angle first then size (portrait to landscape)",
                Some((port, Some(DisplayRotation::R0))),
                &[
                    (port, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R0), false),
                    (land, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R90), true),
                ],
            ),
            (
                "angle first then size on landscape-natural screen",
                Some((land, Some(DisplayRotation::R0))),
                &[
                    (land, Some((DisplayRotation::R90, false)), Some(DisplayRotation::R0), false),
                    (port, Some((DisplayRotation::R90, false)), Some(DisplayRotation::R90), true),
                ],
            ),
            (
                "size first then angle",
                Some((land, Some(DisplayRotation::R90))),
                &[
                    (port, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R90), true),
                    (port, Some((DisplayRotation::R0, false)), Some(DisplayRotation::R0), true),
                ],
            ),
            (
                "both at once",
                Some((land, Some(DisplayRotation::R90))),
                &[(port, Some((DisplayRotation::R0, false)), Some(DisplayRotation::R0), true)],
            ),
            (
                "half turn",
                Some((land, Some(DisplayRotation::R90))),
                &[
                    (land, Some((DisplayRotation::R270, true)), Some(DisplayRotation::R270), true),
                    (land, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R90), true),
                ],
            ),
            (
                "unknown angle keeps published rotation",
                Some((land, Some(DisplayRotation::R90))),
                &[(land, None, Some(DisplayRotation::R90), false)],
            ),
            (
                "first sample accepts reported angle regardless of shape",
                None,
                &[(port, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R90), true)],
            ),
            (
                "square window accepts quarter turns in both directions",
                Some((square, Some(DisplayRotation::R0))),
                &[
                    (square, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R90), true),
                    (square, Some((DisplayRotation::R0, false)), Some(DisplayRotation::R0), true),
                ],
            ),
            (
                "window resized without a turn",
                Some((land, Some(DisplayRotation::R90))),
                &[
                    (narrow, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R90), true),
                    (narrow, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R90), false),
                ],
            ),
            (
                "two quick quarter turns ending in half turn with no intermediate size",
                Some((port, Some(DisplayRotation::R0))),
                &[
                    (port, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R0), false),
                    (port, Some((DisplayRotation::R180, false)), Some(DisplayRotation::R180), true),
                ],
            ),
            (
                "two quick quarter turns with only the last size arriving",
                Some((port, Some(DisplayRotation::R0))),
                &[
                    (port, Some((DisplayRotation::R90, true)), Some(DisplayRotation::R0), false),
                    (land, Some((DisplayRotation::R270, true)), Some(DisplayRotation::R270), true),
                ],
            ),
        ];

        for &(name, initial, steps) in cases {
            run(name, initial, steps);
        }

        let with_safe_area = LayoutPublishKey::new(land, 2.125, Some(DisplayRotation::R90), EdgeInsets { left: 24.0, ..no_insets }, no_insets);
        assert_eq!(
            resolved_rotation(Some(with_safe_area), land, Some((DisplayRotation::R0, false))),
            Some(DisplayRotation::R90),
            "inset change while angle arrives before size still keeps published rotation",
        );
    }
}
