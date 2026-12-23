use ctk::EdgeInsets;
use ctk_runtime::state::DisplayRotation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayoutPublishKey {
    physical: [u32; 2],
    scale_bits: u64,
    rotation: Option<DisplayRotation>,
    safe_area_bits: [u32; 4],
}

impl LayoutPublishKey {
    pub(crate) fn new(
        physical: [u32; 2],
        scale: f64,
        rotation: Option<DisplayRotation>,
        safe_area: EdgeInsets,
    ) -> Self {
        let bits = |value: f32| if value == 0.0 { 0.0f32.to_bits() } else { value.to_bits() };
        Self {
            physical,
            scale_bits: (scale + 0.0).to_bits(),
            rotation,
            safe_area_bits: [
                bits(safe_area.top),
                bits(safe_area.right),
                bits(safe_area.bottom),
                bits(safe_area.left),
            ],
        }
    }
}

pub(crate) fn should_publish_layout(
    published: Option<LayoutPublishKey>,
    next: LayoutPublishKey,
    force: bool,
) -> bool {
    force || published != Some(next)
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

        let first = LayoutPublishKey::new(physical, scale, rotation, left_cutout);
        let swapped = LayoutPublishKey::new(physical, scale, rotation, right_cutout);
        let top_only = LayoutPublishKey::new(physical, scale, rotation, top_cutout);
        let same_signed_zero = LayoutPublishKey::new(physical, scale, rotation, negative_zero);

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
}
