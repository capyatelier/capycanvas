use ctk::{EdgeInsets, WindowInsets};

const PORTRAIT_UPSIDE_DOWN: isize = 2;
const LANDSCAPE_RIGHT: isize = 3;
const LANDSCAPE_LEFT: isize = 4;
const MIN_HOUSING_INSET: f32 = 44.0;

fn housing(inset: f32) -> f32 {
    if inset >= MIN_HOUSING_INSET { inset } else { 0.0 }
}

pub(crate) fn cutout(phone: bool, orientation: isize, safe_area: EdgeInsets) -> EdgeInsets {
    if !phone {
        return safe_area;
    }
    match orientation {
        PORTRAIT_UPSIDE_DOWN => EdgeInsets { bottom: safe_area.bottom, ..EdgeInsets::default() },
        LANDSCAPE_RIGHT => EdgeInsets { left: housing(safe_area.left), ..EdgeInsets::default() },
        LANDSCAPE_LEFT => EdgeInsets { right: housing(safe_area.right), ..EdgeInsets::default() },
        _ => EdgeInsets { top: housing(safe_area.top), ..EdgeInsets::default() },
    }
}

pub(crate) fn uikit_window_insets(
    phone: bool,
    orientation: isize,
    landscape: bool,
    safe_area: EdgeInsets,
    keyboard: f32,
    status_bar_h: f32,
) -> WindowInsets {
    WindowInsets {
        safe_area,
        cutout: cutout(phone, orientation, safe_area),
        system_bars: EdgeInsets { top: status_bar_h, ..EdgeInsets::default() },
        keyboard: EdgeInsets { bottom: keyboard, ..EdgeInsets::default() },
        status_bar_top: if !landscape { status_bar_h } else { 0.0 },
        ..WindowInsets::default()
    }
}

#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn titlebar_padding(band: f64, button_height: f64) -> f64 {
    ((band - button_height) / 2.).max(0.).round()
}

#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn titlebar_buttons(spans: impl IntoIterator<Item = [f64; 2]>) -> EdgeInsets {
    let (leading, trailing) = spans.into_iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), [x0, x1]| (lo.min(x0), hi.max(x1)));
    if trailing < leading { EdgeInsets::default() } else { EdgeInsets { left: (trailing + leading.max(0.)) as f32, ..EdgeInsets::default() } }
}

pub(crate) fn keyboard_overlap(view: [f64; 4], keyboard: [f64; 4]) -> f64 {
    let [x, y, width, height] = view;
    let [kx, ky, kwidth, kheight] = keyboard;
    let docked = kx <= x && kx + kwidth >= x + width && ky + kheight >= y + height;
    if docked { (y + height - ky.max(y)).max(0.) } else { 0. }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i_22_phone_cutouts_follow_the_sensor_housing_in_every_orientation() {
        let safe = EdgeInsets { top: 59., right: 47., bottom: 34., left: 47. };
        assert_eq!(cutout(false, LANDSCAPE_LEFT, safe), safe, "an iPad keeps its whole safe area");
        assert_eq!(cutout(true, 1, safe), EdgeInsets { top: 59., ..EdgeInsets::default() });
        assert_eq!(cutout(true, PORTRAIT_UPSIDE_DOWN, safe), EdgeInsets { bottom: 34., ..EdgeInsets::default() });
        assert_eq!(cutout(true, LANDSCAPE_RIGHT, safe), EdgeInsets { left: 47., ..EdgeInsets::default() });
        assert_eq!(cutout(true, LANDSCAPE_LEFT, safe), EdgeInsets { right: 47., ..EdgeInsets::default() });
    }

    #[test]
    fn non_notch_iphone_never_reports_status_bar_as_cutout_while_housing_phones_keep_cutout() {
        for (safe_top, status_h) in [(20.0, 20.0), (20.0, 0.0), (0.0, 0.0), (40.0, 40.0)] {
            let safe = EdgeInsets { top: safe_top, ..EdgeInsets::default() };
            let insets = uikit_window_insets(true, 1, false, safe, 0.0, status_h);
            assert_eq!(
                insets.cutout,
                EdgeInsets::default(),
                "non-notch iPhone portrait (safe_top={safe_top}, status_h={status_h}) must report zero cutout"
            );
            assert_eq!(insets.safe_area.top, safe_top);
            assert_eq!(insets.status_bar_top, status_h);
        }

        let se_land = uikit_window_insets(true, LANDSCAPE_RIGHT, true, EdgeInsets::default(), 0.0, 0.0);
        assert_eq!(se_land.cutout, EdgeInsets::default());
        assert_eq!(se_land.status_bar_top, 0.0);

        for housing in [44.0, 47.0, 59.0, 62.0] {
            let port = uikit_window_insets(
                true,
                1,
                false,
                EdgeInsets { top: housing, bottom: 34.0, ..EdgeInsets::default() },
                0.0,
                housing,
            );
            assert_eq!(port.cutout, EdgeInsets { top: housing, ..EdgeInsets::default() });

            let land_r = uikit_window_insets(
                true,
                LANDSCAPE_RIGHT,
                true,
                EdgeInsets { left: housing, right: housing, bottom: 21.0, ..EdgeInsets::default() },
                0.0,
                0.0,
            );
            assert_eq!(land_r.cutout, EdgeInsets { left: housing, ..EdgeInsets::default() });

            let land_l = uikit_window_insets(
                true,
                LANDSCAPE_LEFT,
                true,
                EdgeInsets { left: housing, right: housing, bottom: 21.0, ..EdgeInsets::default() },
                0.0,
                0.0,
            );
            assert_eq!(land_l.cutout, EdgeInsets { right: housing, ..EdgeInsets::default() });
        }

        let ipad_safe = EdgeInsets { top: 20.0, ..EdgeInsets::default() };
        let ipad = uikit_window_insets(false, 1, false, ipad_safe, 0.0, 20.0);
        assert_eq!(ipad.cutout, ipad_safe);
    }

    #[test]
    fn mob_7_a_docked_keyboard_insets_the_bottom_and_a_floating_one_does_not() {
        let view = [0., 0., 1024., 1366.];
        assert_eq!(keyboard_overlap(view, [0., 1366. - 398., 1024., 398.]), 398.);
        assert_eq!(keyboard_overlap(view, [0., 1366., 1024., 398.]), 0., "a keyboard that slid off screen");
        assert_eq!(keyboard_overlap(view, [312., 700., 400., 300.]), 0., "a floating keyboard covers no edge");
        assert_eq!(keyboard_overlap([0., 100., 1024., 900.], [0., 950., 1024., 416.]), 50., "only the part over the view counts");
    }

    #[test]
    fn the_titlebar_buttons_inset_the_leading_edge_by_their_span_and_its_margin() {
        let buttons = [[9., 23.], [29., 43.], [49., 63.]];
        assert_eq!(titlebar_buttons(buttons), EdgeInsets { left: 72., ..EdgeInsets::default() });
        assert_eq!(titlebar_buttons([[49., 63.], [9., 23.]]), EdgeInsets { left: 72., ..EdgeInsets::default() });
        assert_eq!(titlebar_buttons([]), EdgeInsets::default(), "fullscreen hides every button");
    }

    #[test]
    fn the_titlebar_buttons_sit_centered_in_the_header_band() {
        assert_eq!(titlebar_padding(48., 14.), 17.);
        assert_eq!(titlebar_padding(48., 16.), 16.);
        assert_eq!(titlebar_padding(10., 14.), 0., "a band shorter than a button");
        let pad = titlebar_padding(48., 14.);
        assert_eq!(titlebar_buttons([[pad, pad + 14.], [pad + 23., pad + 37.], [pad + 46., pad + 60.]]).left as f64, pad + 60. + pad);
    }
}
