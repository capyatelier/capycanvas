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
}
