use ctk::EdgeInsets;

const PORTRAIT_UPSIDE_DOWN: isize = 2;
const LANDSCAPE_RIGHT: isize = 3;
const LANDSCAPE_LEFT: isize = 4;

pub(crate) fn cutout(phone: bool, orientation: isize, safe_area: EdgeInsets) -> EdgeInsets {
    if !phone {
        return safe_area;
    }
    match orientation {
        PORTRAIT_UPSIDE_DOWN => EdgeInsets { bottom: safe_area.bottom, ..EdgeInsets::default() },
        LANDSCAPE_RIGHT => EdgeInsets { left: safe_area.left, ..EdgeInsets::default() },
        LANDSCAPE_LEFT => EdgeInsets { right: safe_area.right, ..EdgeInsets::default() },
        _ => EdgeInsets { top: safe_area.top, ..EdgeInsets::default() },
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
