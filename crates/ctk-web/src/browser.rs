use ctk_runtime::platform::FormFactor;

pub(crate) struct BrowserFacts<'a> {
    pub user_agent: &'a str,
    pub platform: &'a str,
    pub client_hints_mobile: Option<bool>,
    pub client_hints_platform: Option<&'a str>,
    pub max_touch_points: u32,
    pub smallest_screen_side: f32,
}

impl BrowserFacts<'_> {
    fn is_mobile_os(&self) -> bool {
        let ipad_as_mac = (self.platform.contains("Mac") || self.user_agent.contains("Macintosh")) && self.max_touch_points > 1;
        self.client_hints_mobile == Some(true)
            || self.client_hints_platform == Some("Android")
            || ["Android", "iPhone", "iPad", "iPod"].iter().any(|system| self.user_agent.contains(system))
            || ipad_as_mac
    }
}

pub(crate) fn classify(facts: &BrowserFacts) -> FormFactor {
    if !facts.is_mobile_os() {
        FormFactor::Desktop
    } else {
        FormFactor::from_smallest_display_width(facts.smallest_screen_side)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardPlatform {
    Apple,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WheelPinchDecoder {
    Exp,
    Additive,
}

pub(crate) fn wheel_pinch_decoder(facts: &BrowserFacts) -> WheelPinchDecoder {
    let is_gecko = facts.user_agent.contains("Firefox/")
        || (facts.user_agent.contains("Gecko/") && !facts.user_agent.contains("like Gecko"));
    if is_gecko && !facts.is_mobile_os() && classify_keyboard(facts) != KeyboardPlatform::Apple {
        WheelPinchDecoder::Additive
    } else {
        WheelPinchDecoder::Exp
    }
}

impl KeyboardPlatform {
    pub(crate) fn primary_modifier(self) -> ctk::PrimaryModifier {
        match self {
            Self::Apple => ctk::PrimaryModifier::Command,
            Self::Other => ctk::PrimaryModifier::Control,
        }
    }
}

pub(crate) fn classify_keyboard(facts: &BrowserFacts) -> KeyboardPlatform {
    let apple = match facts.client_hints_platform.filter(|platform| !platform.is_empty()) {
        Some(platform) => matches!(platform, "macOS" | "iOS"),
        None => {
            facts.platform.starts_with("Mac")
                || ["Macintosh", "iPhone", "iPad", "iPod"].iter().any(|system| facts.user_agent.contains(system) || facts.platform.contains(system))
        }
    };
    if apple { KeyboardPlatform::Apple } else { KeyboardPlatform::Other }
}

pub(crate) fn host_supplies_scroll_momentum(facts: &BrowserFacts) -> bool {
    let windows = match facts.client_hints_platform.filter(|platform| !platform.is_empty()) {
        Some(platform) => platform == "Windows",
        None => facts.platform.starts_with("Win") || facts.user_agent.contains("Windows"),
    };
    classify_keyboard(facts) == KeyboardPlatform::Apple || windows || facts.is_mobile_os()
}

pub(crate) fn blurs_before_refocus(facts: &BrowserFacts) -> bool {
    let webkit = facts.user_agent.contains("AppleWebKit")
        && !facts.user_agent.contains("Chrome/")
        && !facts.user_agent.contains("Chromium/")
        && !facts.user_agent.contains("Edg/");
    let ios = ["iPhone", "iPad", "iPod", "CriOS", "FxiOS", "EdgiOS"]
        .iter()
        .any(|token| facts.user_agent.contains(token))
        || ((facts.platform.contains("Mac") || facts.user_agent.contains("Macintosh")) && facts.max_touch_points > 1);
    !webkit && !ios
}

pub(crate) fn control_click_is_secondary(keyboard: KeyboardPlatform, dom_button: i16, ctrl: bool) -> bool {
    keyboard == KeyboardPlatform::Apple && dom_button == 0 && ctrl
}

pub(crate) fn held_mouse_buttons(dom_buttons: u16, control_click: bool) -> u8 {
    let held = dom_buttons as u8;
    if control_click && held & 0b1 != 0 { held & !0b1 | 0b10 } else { held }
}

#[cfg(target_arch = "wasm32")]
fn read_browser_facts<R>(read: impl FnOnce(&BrowserFacts) -> R) -> Option<R> {
    let window = web_sys::window()?;
    let navigator = window.navigator();
    let hints = js_sys::Reflect::get(&navigator, &"userAgentData".into()).ok().filter(|hints| hints.is_object());
    let hint = |name: &str| hints.as_ref().and_then(|hints| js_sys::Reflect::get(hints, &name.into()).ok());
    let screen = js_sys::Reflect::get(&window, &"screen".into()).ok();
    let side = |name: &str| screen.as_ref().and_then(|screen| js_sys::Reflect::get(screen, &name.into()).ok()).and_then(|value| value.as_f64());
    let smallest_screen_side = match (side("width"), side("height")) {
        (Some(width), Some(height)) => width.min(height) as f32,
        _ => f32::MAX,
    };
    Some(read(&BrowserFacts {
        user_agent: &navigator.user_agent().unwrap_or_default(),
        platform: &navigator.platform().unwrap_or_default(),
        client_hints_mobile: hint("mobile").and_then(|value| value.as_bool()),
        client_hints_platform: hint("platform").and_then(|value| value.as_string()).as_deref(),
        max_touch_points: navigator.max_touch_points().max(0) as u32,
        smallest_screen_side,
    }))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn screen_metrics(scale: f64) -> Option<ctk_runtime::state::ScreenMetrics> {
    let screen = js_sys::Reflect::get(&web_sys::window()?.into(), &"screen".into()).ok()?;
    let side = |name: &str| js_sys::Reflect::get(&screen, &name.into()).ok()?.as_f64();
    ctk_runtime::state::ScreenMetrics::from_logical([side("width")?, side("height")?], scale)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_form_factor() -> FormFactor {
    read_browser_facts(classify).unwrap_or(FormFactor::Desktop)
}

#[cfg(target_arch = "wasm32")]
pub fn browser_keyboard_platform() -> KeyboardPlatform {
    read_browser_facts(classify_keyboard).unwrap_or(KeyboardPlatform::Other)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_wheel_pinch_decoder() -> WheelPinchDecoder {
    read_browser_facts(wheel_pinch_decoder).unwrap_or(WheelPinchDecoder::Exp)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_host_scroll_momentum() -> bool {
    read_browser_facts(host_supplies_scroll_momentum).unwrap_or(false)
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_blurs_before_refocus() -> bool {
    read_browser_facts(blurs_before_refocus).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP_CHROME: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
    const ANDROID_PHONE: &str = "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
    const ANDROID_TABLET: &str = "Mozilla/5.0 (Linux; Android 14; SM-X900) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
    const MAC_CHROME: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
    const WINDOWS_CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
    const WINDOWS_FIREFOX: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:140.0) Gecko/20100101 Firefox/140.0";
    const CHROME_OS: &str = "Mozilla/5.0 (X11; CrOS x86_64 14541.0.0) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
    const IPAD_SAFARI: &str = "Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
    const MAC_SAFARI: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
    const IPHONE_SAFARI: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";

    fn facts<'a>(user_agent: &'a str, platform: &'a str, hints: Option<(bool, &'a str)>, max_touch_points: u32, side: f32) -> BrowserFacts<'a> {
        BrowserFacts {
            user_agent, platform, client_hints_mobile: hints.map(|(mobile, _)| mobile), client_hints_platform: hints.map(|(_, platform)| platform),
            max_touch_points, smallest_screen_side: side,
        }
    }

    #[test]
    fn browsers_are_classified_by_their_system_and_not_by_the_primary_pointer() {
        let cases = [
            ("desktop Chrome on Linux", facts(DESKTOP_CHROME, "Linux x86_64", Some((false, "Linux")), 0, 1080.), FormFactor::Desktop),
            ("desktop Chrome with a touch screen", facts(DESKTOP_CHROME, "Linux x86_64", Some((false, "Linux")), 10, 1080.), FormFactor::Desktop),
            ("Android Chrome phone", facts(ANDROID_PHONE, "Linux armv81", Some((true, "Android")), 5, 412.), FormFactor::Phone),
            ("Android Chrome tablet reports mobile false", facts(ANDROID_TABLET, "Linux armv81", Some((false, "Android")), 5, 800.), FormFactor::Tablet),
            ("Android Chrome tablet without client hints", facts(ANDROID_TABLET, "Linux armv81", None, 5, 800.), FormFactor::Tablet),
            ("Android Chrome phone without client hints", facts(ANDROID_PHONE, "Linux armv81", None, 5, 412.), FormFactor::Phone),
            ("iPadOS Safari reporting as a Mac", facts(MAC_SAFARI, "MacIntel", None, 5, 820.), FormFactor::Tablet),
            ("iPhone Safari", facts(IPHONE_SAFARI, "iPhone", None, 5, 390.), FormFactor::Phone),
            ("desktop Safari", facts(MAC_SAFARI, "MacIntel", None, 0, 1117.), FormFactor::Desktop),
            ("desktop Safari with a trackpad", facts(MAC_SAFARI, "MacIntel", None, 1, 1117.), FormFactor::Desktop),
        ];
        for (name, facts, expected) in cases {
            assert_eq!(classify(&facts), expected, "{name}");
        }
    }

    #[test]
    fn keyboards_are_classified_by_client_hints_then_by_platform_and_user_agent() {
        let cases = [
            ("macOS Chrome with client hints", facts(MAC_CHROME, "MacIntel", Some((false, "macOS")), 0, 1117.), KeyboardPlatform::Apple),
            ("macOS Safari without client hints", facts(MAC_SAFARI, "MacIntel", None, 0, 1117.), KeyboardPlatform::Apple),
            ("macOS Safari with a trackpad", facts(MAC_SAFARI, "MacIntel", None, 1, 1117.), KeyboardPlatform::Apple),
            ("iPadOS Safari reporting as a Mac", facts(MAC_SAFARI, "MacIntel", None, 5, 820.), KeyboardPlatform::Apple),
            ("iPadOS Safari reporting as an iPad", facts(IPAD_SAFARI, "iPad", None, 5, 820.), KeyboardPlatform::Apple),
            ("iPhone Safari", facts(IPHONE_SAFARI, "iPhone", None, 5, 390.), KeyboardPlatform::Apple),
            ("Windows Chrome with client hints", facts(WINDOWS_CHROME, "Win32", Some((false, "Windows")), 0, 1080.), KeyboardPlatform::Other),
            ("Windows Chrome without client hints", facts(WINDOWS_CHROME, "Win32", None, 0, 1080.), KeyboardPlatform::Other),
            ("Windows Firefox", facts(WINDOWS_FIREFOX, "Win32", None, 0, 1080.), KeyboardPlatform::Other),
            ("Linux Chrome", facts(DESKTOP_CHROME, "Linux x86_64", Some((false, "Linux")), 0, 1080.), KeyboardPlatform::Other),
            ("ChromeOS", facts(CHROME_OS, "Linux x86_64", Some((false, "Chrome OS")), 0, 1080.), KeyboardPlatform::Other),
            ("Android Chrome tablet", facts(ANDROID_TABLET, "Linux armv81", Some((false, "Android")), 5, 800.), KeyboardPlatform::Other),
            ("Android Chrome phone without client hints", facts(ANDROID_PHONE, "Linux armv81", None, 5, 412.), KeyboardPlatform::Other),
            ("client hints win over a Mac user agent", facts(MAC_CHROME, "MacIntel", Some((false, "Windows")), 0, 1117.), KeyboardPlatform::Other),
            ("empty client hints fall back to the user agent", facts(MAC_CHROME, "MacIntel", Some((false, "")), 0, 1117.), KeyboardPlatform::Apple),
        ];
        for (name, facts, expected) in cases {
            assert_eq!(classify_keyboard(&facts), expected, "{name}");
        }
    }

    #[test]
    fn apple_keyboards_use_command_and_others_control_as_the_primary_modifier() {
        assert_eq!(KeyboardPlatform::Apple.primary_modifier(), ctk::PrimaryModifier::Command);
        assert_eq!(KeyboardPlatform::Other.primary_modifier(), ctk::PrimaryModifier::Control);
    }

    #[test]
    fn control_click_is_secondary_only_on_apple_keyboards_and_only_for_the_primary_button() {
        assert!(control_click_is_secondary(KeyboardPlatform::Apple, 0, true));
        assert!(!control_click_is_secondary(KeyboardPlatform::Apple, 0, false));
        assert!(!control_click_is_secondary(KeyboardPlatform::Apple, 2, true));
        assert!(!control_click_is_secondary(KeyboardPlatform::Other, 0, true));
    }

    #[test]
    fn a_control_click_drag_holds_the_secondary_button() {
        assert_eq!(held_mouse_buttons(0b1, true), 0b10);
        assert_eq!(held_mouse_buttons(0b101, true), 0b110);
        assert_eq!(held_mouse_buttons(0b1, false), 0b1);
        assert_eq!(held_mouse_buttons(0, true), 0);
    }

    #[test]
    fn wheel_pinch_decoder_uses_additive_only_for_firefox_on_windows_and_linux() {
        const LINUX_FIREFOX: &str = "Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0";
        const MAC_FIREFOX: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10.15; rv:140.0) Gecko/20100101 Firefox/140.0";
        const ANDROID_FIREFOX: &str = "Mozilla/5.0 (Android 15; Mobile; rv:140.0) Gecko/140.0 Firefox/140.0";
        const WINDOWS_EDGE: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0";
        let cases = [
            ("Windows Firefox", facts(WINDOWS_FIREFOX, "Win32", None, 0, 1080.), WheelPinchDecoder::Additive),
            ("Linux Firefox", facts(LINUX_FIREFOX, "Linux x86_64", None, 0, 1080.), WheelPinchDecoder::Additive),
            ("macOS Firefox", facts(MAC_FIREFOX, "MacIntel", None, 0, 1117.), WheelPinchDecoder::Exp),
            ("Android Firefox", facts(ANDROID_FIREFOX, "Linux armv81", None, 5, 412.), WheelPinchDecoder::Exp),
            ("Windows Chrome", facts(WINDOWS_CHROME, "Win32", Some((false, "Windows")), 0, 1080.), WheelPinchDecoder::Exp),
            ("Windows Edge", facts(WINDOWS_EDGE, "Win32", Some((false, "Windows")), 0, 1080.), WheelPinchDecoder::Exp),
            ("Linux Chrome", facts(DESKTOP_CHROME, "Linux x86_64", Some((false, "Linux")), 0, 1080.), WheelPinchDecoder::Exp),
            ("macOS Chrome", facts(MAC_CHROME, "MacIntel", Some((false, "macOS")), 0, 1117.), WheelPinchDecoder::Exp),
            ("macOS Safari", facts(MAC_SAFARI, "MacIntel", None, 0, 1117.), WheelPinchDecoder::Exp),
            ("iPadOS Safari", facts(IPAD_SAFARI, "iPad", None, 5, 820.), WheelPinchDecoder::Exp),
        ];
        for (name, facts, expected) in cases {
            assert_eq!(wheel_pinch_decoder(&facts), expected, "{name}");
        }
    }

    #[test]
    fn mac_windows_and_mobile_browsers_keep_host_scroll_momentum_while_linux_desktop_uses_local_release() {
        assert!(host_supplies_scroll_momentum(&facts(MAC_CHROME, "MacIntel", Some((false, "macOS")), 0, 1117.)));
        assert!(host_supplies_scroll_momentum(&facts(MAC_SAFARI, "MacIntel", None, 0, 1117.)));
        assert!(host_supplies_scroll_momentum(&facts(WINDOWS_CHROME, "Win32", Some((false, "Windows")), 0, 1080.)));
        assert!(host_supplies_scroll_momentum(&facts(WINDOWS_FIREFOX, "Win32", None, 0, 1080.)));
        assert!(host_supplies_scroll_momentum(&facts(IPAD_SAFARI, "iPad", None, 5, 820.)));
        assert!(host_supplies_scroll_momentum(&facts(ANDROID_TABLET, "Linux armv81", Some((false, "Android")), 5, 800.)));
        assert!(!host_supplies_scroll_momentum(&facts(DESKTOP_CHROME, "Linux x86_64", Some((false, "Linux")), 0, 1080.)));
        assert!(!host_supplies_scroll_momentum(&facts(CHROME_OS, "Linux x86_64", Some((false, "Chrome OS")), 0, 1080.)));
    }

    #[test]
    fn safari_and_ios_never_blur_before_refocus_while_android_chrome_does() {
        const IOS_CHROME: &str = "Mozilla/5.0 (iPad; CPU OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/140.0.0.0 Mobile/15E148 Safari/604.1";
        const WEBKIT_GTK: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
        assert!(blurs_before_refocus(&facts(ANDROID_PHONE, "Linux armv81", Some((true, "Android")), 5, 412.)));
        assert!(blurs_before_refocus(&facts(ANDROID_TABLET, "Linux armv81", Some((false, "Android")), 5, 800.)));
        assert!(!blurs_before_refocus(&facts(IPAD_SAFARI, "iPad", None, 5, 820.)));
        assert!(!blurs_before_refocus(&facts(MAC_SAFARI, "MacIntel", None, 5, 820.)));
        assert!(!blurs_before_refocus(&facts(IPHONE_SAFARI, "iPhone", None, 5, 390.)));
        assert!(!blurs_before_refocus(&facts(IOS_CHROME, "iPad", None, 5, 820.)));
        assert!(!blurs_before_refocus(&facts(MAC_SAFARI, "MacIntel", None, 0, 1117.)));
        assert!(!blurs_before_refocus(&facts(WEBKIT_GTK, "Linux x86_64", None, 0, 1080.)));
    }
}
