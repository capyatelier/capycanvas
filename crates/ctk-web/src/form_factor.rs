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

#[cfg(target_arch = "wasm32")]
pub(crate) fn browser_form_factor() -> FormFactor {
    let Some(window) = web_sys::window() else { return FormFactor::Desktop };
    let navigator = window.navigator();
    let hints = js_sys::Reflect::get(&navigator, &"userAgentData".into()).ok().filter(|hints| hints.is_object());
    let hint = |name: &str| hints.as_ref().and_then(|hints| js_sys::Reflect::get(hints, &name.into()).ok());
    let screen = js_sys::Reflect::get(&window, &"screen".into()).ok();
    let side = |name: &str| screen.as_ref().and_then(|screen| js_sys::Reflect::get(screen, &name.into()).ok()).and_then(|value| value.as_f64());
    let smallest_screen_side = match (side("width"), side("height")) {
        (Some(width), Some(height)) => width.min(height) as f32,
        _ => f32::MAX,
    };
    classify(&BrowserFacts {
        user_agent: &navigator.user_agent().unwrap_or_default(),
        platform: &navigator.platform().unwrap_or_default(),
        client_hints_mobile: hint("mobile").and_then(|value| value.as_bool()),
        client_hints_platform: hint("platform").and_then(|value| value.as_string()).as_deref(),
        max_touch_points: navigator.max_touch_points().max(0) as u32,
        smallest_screen_side,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DESKTOP_CHROME: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
    const ANDROID_PHONE: &str = "Mozilla/5.0 (Linux; Android 15; Pixel 9) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Mobile Safari/537.36";
    const ANDROID_TABLET: &str = "Mozilla/5.0 (Linux; Android 14; SM-X900) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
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
}
