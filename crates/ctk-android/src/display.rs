use std::sync::Mutex;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DisplayColor {
    pub wide_gamut: bool,
    pub hdr10: bool,
    pub peak_nits: Option<f32>,
}

const HDR_TYPE_HDR10: i32 = 2;
const HDR_TYPE_HDR10_PLUS: i32 = 4;
const HDR_HEADROOM_SDK: i32 = 35;

static DISPLAY: Mutex<(u64, DisplayColor)> = Mutex::new((0, DisplayColor { wide_gamut: false, hdr10: false, peak_nits: None }));

pub(crate) fn display_color(sdk: i32, wide_gamut: bool, hdr_types: &[i32], max_luminance: f32) -> DisplayColor {
    let hdr10 = sdk >= HDR_HEADROOM_SDK && hdr_types.iter().any(|kind| matches!(*kind, HDR_TYPE_HDR10 | HDR_TYPE_HDR10_PLUS));
    DisplayColor { wide_gamut, hdr10, peak_nits: (max_luminance.is_finite() && max_luminance > 0.0).then_some(max_luminance) }
}

pub(crate) fn publish(color: DisplayColor) {
    let mut display = DISPLAY.lock().unwrap();
    if display.1 != color {
        *display = (display.0 + 1, color);
    }
}

pub fn current_display_color() -> (u64, DisplayColor) {
    *DISPLAY.lock().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_16_hdr10_displays_report_hdr_from_android_15_with_their_peak_and_gamut() {
        assert_eq!(display_color(35, true, &[1, 2], 1000.0), DisplayColor { wide_gamut: true, hdr10: true, peak_nits: Some(1000.0) });
        assert_eq!(display_color(35, false, &[4], 0.0), DisplayColor { wide_gamut: false, hdr10: true, peak_nits: None });
        assert!(!display_color(34, true, &[2], 800.0).hdr10, "HDR output needs the Android 15 headroom control");
        assert!(!display_color(36, true, &[1, 3], 800.0).hdr10, "Dolby Vision and HLG alone are not HDR10");
        let before = current_display_color();
        publish(display_color(36, true, &[2], 600.0));
        let changed = current_display_color();
        publish(display_color(36, true, &[2], 600.0));
        assert!(changed.0 > before.0 && current_display_color() == changed, "only a change bumps the revision");
    }
}
