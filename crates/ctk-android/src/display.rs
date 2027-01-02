use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayColor {
    pub wide_gamut: bool,
    pub hdr10: bool,
    pub ratio_available: bool,
    pub hdr_ratio: f32,
    pub highest_ratio: Option<f32>,
    pub display_id: i32,
    pub hosted_hdr: bool,
    pub host_display_id: Option<i32>,
}

impl Default for DisplayColor {
    fn default() -> Self {
        Self { wide_gamut: false, hdr10: false, ratio_available: false, hdr_ratio: 1.0, highest_ratio: None, display_id: -1, hosted_hdr: false, host_display_id: None }
    }
}

const HDR_TYPE_HDR10: i32 = 2;
const HDR_TYPE_HDR10_PLUS: i32 = 4;
const HDR_HEADROOM_SDK: i32 = 35;
const HDR_HIGHEST_RATIO_SDK: i32 = 36;
pub const HDR_REQUEST_CEILING: f32 = 8.0;

struct DisplayState {
    revision: u64,
    color: DisplayColor,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

static DISPLAY: Mutex<DisplayState> = Mutex::new(DisplayState {
    revision: 0,
    color: DisplayColor { wide_gamut: false, hdr10: false, ratio_available: false, hdr_ratio: 1.0, highest_ratio: None, display_id: -1, hosted_hdr: false, host_display_id: None },
    wake: None,
});

pub fn sanitize_ratio(ratio_available: bool, ratio: f32) -> f32 {
    if ratio_available && ratio.is_finite() && ratio > 1.0 { ratio } else { 1.0 }
}

pub fn sanitize_highest_ratio(sdk: i32, ratio_available: bool, highest_ratio: f32) -> Option<f32> {
    (sdk >= HDR_HIGHEST_RATIO_SDK && ratio_available && highest_ratio.is_finite() && highest_ratio > 0.0).then_some(highest_ratio)
}

pub fn hdr_host_eligible(sdk: i32, hdr_types: &[i32], ratio_available: bool, highest_ratio: Option<f32>) -> bool {
    sdk >= HDR_HEADROOM_SDK
        && ratio_available
        && hdr_types.iter().any(|kind| matches!(*kind, HDR_TYPE_HDR10 | HDR_TYPE_HDR10_PLUS))
        && (sdk < HDR_HIGHEST_RATIO_SDK || highest_ratio.is_some_and(|max| max > 1.0))
}

#[allow(clippy::too_many_arguments)]
pub fn display_color(
    sdk: i32, wide_gamut: bool, hdr_types: &[i32], ratio_available: bool,
    ratio: f32, highest_ratio: f32, display_id: i32, hosted: bool, host_display_id: i32,
) -> DisplayColor {
    let highest_ratio = sanitize_highest_ratio(sdk, ratio_available, highest_ratio);
    let hdr10 = hdr_host_eligible(sdk, hdr_types, ratio_available, highest_ratio);
    let host_display_id = (hosted && host_display_id >= 0).then_some(host_display_id);
    DisplayColor {
        wide_gamut,
        hdr10,
        ratio_available: sdk >= HDR_HEADROOM_SDK && ratio_available,
        hdr_ratio: sanitize_ratio(ratio_available, ratio),
        highest_ratio,
        display_id,
        hosted_hdr: host_display_id.is_some(),
        host_display_id,
    }
}

pub fn desired_hdr_headroom(wants_hdr: bool, display: DisplayColor) -> f32 {
    if !wants_hdr || !display.hosted_hdr || !display.hdr10 || display.host_display_id != Some(display.display_id) {
        return 1.0;
    }
    display.highest_ratio.map_or(HDR_REQUEST_CEILING, |max| HDR_REQUEST_CEILING.min(max).max(1.0))
}

pub fn effective_headroom(request: f32, display: DisplayColor) -> f32 {
    let req = if request.is_finite() && request > 1.0 { request } else { 1.0 };
    req.min(sanitize_ratio(display.ratio_available, display.hdr_ratio))
}

pub fn set_display_wake(wake: Arc<dyn Fn() + Send + Sync>) {
    DISPLAY.lock().unwrap().wake = Some(wake);
}

pub(crate) fn publish(color: DisplayColor) -> bool {
    let wake = {
        let mut state = DISPLAY.lock().unwrap();
        if state.color == color { return false; }
        state.revision += 1;
        state.color = color;
        state.wake.clone()
    };
    if let Some(wake) = wake { wake(); }
    true
}

pub fn current_display_color() -> (u64, DisplayColor) {
    let state = DISPLAY.lock().unwrap();
    (state.revision, state.color)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn hdr_gate_checks_sdk_hdr10_ratio_availability_and_api36_highest_ratio() {
        assert!(!hdr_host_eligible(34, &[2], true, Some(4.0)));
        assert!(hdr_host_eligible(35, &[1, 2], true, None));
        assert!(hdr_host_eligible(35, &[4], true, Some(1.0)));
        assert!(!hdr_host_eligible(35, &[2], false, None));
        assert!(!hdr_host_eligible(35, &[1, 3], true, None));
        assert!(!hdr_host_eligible(36, &[2], true, None));
        assert!(!hdr_host_eligible(36, &[2], true, Some(1.0)));
        assert!(hdr_host_eligible(36, &[2], true, Some(1.5)));
        assert!(!display_color(36, true, &[2], true, 1.0, f32::NAN, 0, false, -1).hdr10);
        assert!(!display_color(36, true, &[2], true, 1.0, 1.0, 0, false, -1).hdr10);
        assert!(display_color(36, true, &[2], true, 1.0, 7.99988, 0, true, 0).hdr10);
    }

    #[test]
    fn ratio_sanitizing_and_effective_headroom_follow_exact_finite_limit_without_step() {
        let base = display_color(35, true, &[2], true, 1.0, 0.0, 0, true, 0);
        for (available, raw, expected) in [
            (false, 4.0, 1.0),
            (true, f32::NAN, 1.0),
            (true, f32::INFINITY, 1.0),
            (true, 0.5, 1.0),
            (true, 1.0, 1.0),
            (true, 1.0001, 1.0001),
            (true, 2.0, 2.0),
            (true, 7.99988, 7.99988),
            (true, 1.0, 1.0),
        ] {
            let mut d = base;
            d.ratio_available = available;
            d.hdr_ratio = raw;
            assert_eq!(effective_headroom(8.0, d), expected, "available={available} raw={raw}");
        }
        let d4 = display_color(36, true, &[2], true, 7.99988, 4.0, 0, true, 0);
        let req = desired_hdr_headroom(true, d4);
        assert_eq!(req, 4.0);
        assert_eq!(effective_headroom(req, d4), 4.0);
        assert_eq!(effective_headroom(1.0, d4), 1.0);
    }

    #[test]
    fn desired_headroom_caps_at_8_and_drops_to_1_off_display_or_when_inactive() {
        let api35 = display_color(35, true, &[2], true, 2.0, 0.0, 0, true, 0);
        assert_eq!(desired_hdr_headroom(true, api35), 8.0);
        assert_eq!(desired_hdr_headroom(false, api35), 1.0);

        let api36_high = display_color(36, true, &[2], true, 2.0, 12.0, 0, true, 0);
        assert_eq!(desired_hdr_headroom(true, api36_high), 8.0);

        let api36_mid = display_color(36, true, &[2], true, 2.0, 3.5, 0, true, 0);
        assert_eq!(desired_hdr_headroom(true, api36_mid), 3.5);

        let other_display = display_color(35, true, &[2], true, 4.0, 0.0, 2, true, 0);
        assert_eq!(desired_hdr_headroom(true, other_display), 1.0);

        let unhosted = display_color(35, true, &[2], true, 4.0, 0.0, 0, false, -1);
        assert_eq!(desired_hdr_headroom(true, unhosted), 1.0);
    }

    #[test]
    fn publish_coalesces_to_newest_value_and_wakes_only_on_change() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let w = Arc::clone(&wakes);
        set_display_wake(Arc::new(move || { w.fetch_add(1, Ordering::AcqRel); }));
        let first = display_color(35, true, &[2], true, 1.0, 0.0, 0, true, 0);
        let mid = display_color(35, true, &[2], true, 2.0, 0.0, 0, true, 0);
        let latest = display_color(35, true, &[2], true, 7.99988, 0.0, 0, true, 0);
        let _ = publish(first);
        let wakes_after_first = wakes.load(Ordering::Acquire);
        let rev_after_first = current_display_color().0;
        assert!(!publish(first));
        assert_eq!(wakes.load(Ordering::Acquire), wakes_after_first);
        assert_eq!(current_display_color().0, rev_after_first);

        assert!(publish(mid));
        assert!(publish(latest));
        let (rev, shown) = current_display_color();
        assert_eq!(shown.hdr_ratio, 7.99988);
        assert_eq!(rev, rev_after_first + 2);
        assert_eq!(wakes.load(Ordering::Acquire), wakes_after_first + 2);
    }
}
