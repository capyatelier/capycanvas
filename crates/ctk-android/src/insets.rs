use ctk::{CornerRadii, EdgeInsets, WindowInsets};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RawInsets {
    pub(crate) safe_area_px: [f32; 4],
    pub(crate) cutout_px: [f32; 4],
    pub(crate) system_bars_px: [f32; 4],
    pub(crate) keyboard_px: f32,
    pub(crate) corners_px: [f32; 4],
    pub(crate) system_gestures_px: [f32; 4],
    pub(crate) system_bars_visible: bool,
    pub(crate) status_bar_top_px: f32,
}

pub(crate) fn window_insets(raw: RawInsets, scale: f64) -> WindowInsets {
    let logical = |px: f32| (f64::from(px.max(0.0)) / scale.max(0.5)) as f32;
    let edges = |[top, right, bottom, left]: [f32; 4]| EdgeInsets {
        top: logical(top),
        right: logical(right),
        bottom: logical(bottom),
        left: logical(left),
    };
    let [top_left, top_right, bottom_right, bottom_left] = raw.corners_px;
    WindowInsets {
        safe_area: edges(raw.safe_area_px),
        titlebar_controls: EdgeInsets::default(),
        cutout: edges(raw.cutout_px),
        system_bars: edges(raw.system_bars_px),
        keyboard: EdgeInsets { bottom: logical(raw.keyboard_px), ..EdgeInsets::default() },
        system_gestures: edges(raw.system_gestures_px),
        corners: CornerRadii {
            top_left: logical(top_left),
            top_right: logical(top_right),
            bottom_right: logical(bottom_right),
            bottom_left: logical(bottom_left),
        },
        system_bars_visible: raw.system_bars_visible,
        status_bar_top: logical(raw.status_bar_top_px),
    }
}

pub(crate) fn exclusion_coords(rects: impl IntoIterator<Item = [f32; 4]>, scale: f64) -> Vec<i32> {
    let scale = scale.max(0.5);
    let mut coords = Vec::new();
    for [x, y, width, height] in rects {
        if !x.is_finite() || !y.is_finite() || !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            continue;
        }
        let left = (f64::from(x) * scale).floor() as i32;
        let top = (f64::from(y) * scale).floor() as i32;
        let right = (f64::from(x + width) * scale).ceil() as i32;
        let bottom = (f64::from(y + height) * scale).ceil() as i32;
        if right > left && bottom > top {
            coords.extend_from_slice(&[left, top, right, bottom]);
        }
    }
    coords
}

#[cfg(test)]
mod tests {
    use super::RawInsets;

    #[test]
    fn mob_7_full_bleed_portrait_insets_become_logical_window_insets() {
        let insets = super::window_insets(
            RawInsets {
                safe_area_px: [96.0, 0.0, 48.0, 0.0],
                cutout_px: [80.0, 0.0, 0.0, 0.0],
                system_bars_px: [96.0, 0.0, 48.0, 0.0],
                keyboard_px: 840.0,
                corners_px: [96.0, 96.0, 64.0, -4.0],
                system_gestures_px: [16.0, 48.0, 48.0, 48.0],
                system_bars_visible: true,
                status_bar_top_px: 96.0,
            },
            2.0,
        );
        assert_eq!(insets.safe_area, ctk::EdgeInsets { top: 48.0, right: 0.0, bottom: 24.0, left: 0.0 });
        assert_eq!(insets.cutout, ctk::EdgeInsets { top: 40.0, right: 0.0, bottom: 0.0, left: 0.0 });
        assert_eq!(insets.system_bars, ctk::EdgeInsets { top: 48.0, right: 0.0, bottom: 24.0, left: 0.0 });
        assert_eq!(insets.keyboard, ctk::EdgeInsets { bottom: 420.0, ..Default::default() });
        assert_eq!(insets.system_gestures, ctk::EdgeInsets { top: 8.0, right: 24.0, bottom: 24.0, left: 24.0 });
        assert!(insets.system_bars_visible);
        assert_eq!(insets.status_bar_top, 48.0);
        assert_eq!(insets.corners.to_array(), [48.0, 48.0, 32.0, 0.0]);

        let hidden_zen = super::window_insets(
            RawInsets {
                safe_area_px: [80.0, 0.0, 0.0, 0.0],
                cutout_px: [80.0, 0.0, 0.0, 0.0],
                system_bars_px: [0.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [96.0, 96.0, 64.0, 64.0],
                system_gestures_px: [0.0, 48.0, 48.0, 48.0],
                system_bars_visible: false,
                status_bar_top_px: 96.0,
            },
            2.0,
        );
        assert!(!hidden_zen.system_bars_visible);
        assert_eq!(hidden_zen.system_bars, ctk::EdgeInsets::default());
        assert_eq!(hidden_zen.status_bar_top, 48.0);
    }

    #[test]
    fn full_bleed_landscape_cutout_insets_preserve_side_cutouts_when_bars_hidden() {
        let left_cutout = super::window_insets(
            RawInsets {
                safe_area_px: [0.0, 0.0, 0.0, 96.0],
                cutout_px: [0.0, 0.0, 0.0, 96.0],
                system_bars_px: [0.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [72.0, 72.0, 72.0, 72.0],
                system_gestures_px: [0.0, 72.0, 48.0, 96.0],
                system_bars_visible: false,
                status_bar_top_px: 72.0,
            },
            3.0,
        );
        assert_eq!(left_cutout.safe_area, ctk::EdgeInsets { top: 0.0, right: 0.0, bottom: 0.0, left: 32.0 });
        assert_eq!(left_cutout.cutout, ctk::EdgeInsets { top: 0.0, right: 0.0, bottom: 0.0, left: 32.0 });
        assert_eq!(left_cutout.system_bars, ctk::EdgeInsets::default());
        assert!(!left_cutout.system_bars_visible);
        assert_eq!(left_cutout.status_bar_top, 24.0);

        let right_cutout = super::window_insets(
            RawInsets {
                safe_area_px: [0.0, 96.0, 0.0, 0.0],
                cutout_px: [0.0, 96.0, 0.0, 0.0],
                system_bars_px: [0.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [72.0, 72.0, 72.0, 72.0],
                system_gestures_px: [0.0, 96.0, 48.0, 72.0],
                system_bars_visible: false,
                status_bar_top_px: 72.0,
            },
            3.0,
        );
        assert_eq!(right_cutout.safe_area, ctk::EdgeInsets { top: 0.0, right: 32.0, bottom: 0.0, left: 0.0 });
        assert_eq!(right_cutout.cutout, ctk::EdgeInsets { top: 0.0, right: 32.0, bottom: 0.0, left: 0.0 });
    }

    #[test]
    fn exclusion_coords_scale_to_physical_pixel_bounds_and_drop_empty_rects() {
        let coords = super::exclusion_coords(
            [[0.0, 100.2, 48.0, 48.3], [10.0, 20.0, 0.0, 30.0], [f32::NAN, 0.0, 10.0, 10.0]],
            2.5,
        );
        assert_eq!(coords, vec![0, 250, 120, 372]);
    }

    #[test]
    fn android_bars_visible_ignores_status_bars_so_rails_keep_full_exclusions() {
        let shell_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../apps/layer-android/gpu/src/main/java/art/capycanvas/ctk/CtkShell.kt");
        let shell_src = std::fs::read_to_string(shell_path).expect("read CtkShell.kt");
        let start = shell_src.find("val barsVisible =").expect("barsVisible declaration");
        let end = shell_src[start..].find("nativeInsets(").expect("nativeInsets call") + start;
        let expr = &shell_src[start..end];
        assert!(expr.contains("navigationBars()"), "barsVisible must check navigationBars(): {expr}");
        assert!(expr.contains("ime()"), "barsVisible must check ime(): {expr}");
        assert!(!expr.contains("statusBars()"), "barsVisible must not include statusBars(): {expr}");

        let status_only = super::window_insets(
            RawInsets {
                safe_area_px: [72.0, 0.0, 48.0, 0.0],
                cutout_px: [64.0, 0.0, 0.0, 0.0],
                system_bars_px: [72.0, 0.0, 0.0, 0.0],
                keyboard_px: 0.0,
                corners_px: [88.0, 88.0, 88.0, 88.0],
                system_gestures_px: [0.0, 48.0, 48.0, 48.0],
                system_bars_visible: false,
                status_bar_top_px: 72.0,
            },
            2.0,
        );
        assert!(!status_only.system_bars_visible);
        assert_eq!(status_only.system_bars.top, 36.0);
        assert_eq!(status_only.status_bar_top, 36.0);
    }
}
