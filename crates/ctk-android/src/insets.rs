use ctk::{CornerRadii, EdgeInsets, WindowInsets};

pub(crate) fn window_insets(keyboard_px: f32, [top_left, top_right, bottom_right, bottom_left]: [f32; 4], scale: f64) -> WindowInsets {
    let logical = |px: f32| (f64::from(px.max(0.0)) / scale.max(0.5)) as f32;
    WindowInsets {
        keyboard: EdgeInsets { bottom: logical(keyboard_px), ..EdgeInsets::default() },
        corners: CornerRadii { top_left: logical(top_left), top_right: logical(top_right), bottom_right: logical(bottom_right), bottom_left: logical(bottom_left) },
        ..WindowInsets::default()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mob_7_the_keyboard_and_rounded_corners_become_logical_window_insets() {
        let insets = super::window_insets(840.0, [96.0, 96.0, 0.0, -4.0], 2.0);
        assert_eq!(insets.keyboard, ctk::EdgeInsets { bottom: 420.0, ..Default::default() });
        assert_eq!(insets.corners.to_array(), [48.0, 48.0, 0.0, 0.0]);
        assert_eq!((insets.safe_area, insets.cutout), Default::default(), "the shell already lays its surface out inside the bars and cutout");
    }
}
