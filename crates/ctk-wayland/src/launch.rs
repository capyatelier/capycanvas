use std::ffi::OsString;
use std::sync::{Arc, Mutex};

pub(crate) type Activate = Arc<dyn Fn(String) + Send + Sync>;

pub fn launch_token() -> Option<String> {
    ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"].into_iter().find_map(|variable| std::env::var(variable).ok().filter(|token| !token.is_empty()))
}

pub fn launched_on_x11() -> bool { is_x11(|name| std::env::var_os(name)) }

fn is_x11(var: impl Fn(&str) -> Option<OsString>) -> bool {
    var("DISPLAY").is_some_and(|display| !display.is_empty()) && var("XDG_SESSION_TYPE").is_none_or(|session| session != "wayland")
}

enum Window {
    Unmapped(Vec<String>),
    Mapping(Option<Activate>),
}

#[derive(Clone)]
pub struct Launches(Arc<Mutex<Window>>);

impl Launches {
    pub fn new(own: Option<String>) -> Self { Self(Arc::new(Mutex::new(Window::Unmapped(own.into_iter().collect())))) }

    pub(crate) fn finish(&self, token: String) {
        match &mut *self.0.lock().unwrap() {
            Window::Unmapped(waiting) => waiting.push(token),
            Window::Mapping(activate) => if let Some(activate) = activate { activate(token) },
        }
    }

    pub(crate) fn window_maps(&self, activate: &Option<Activate>) {
        let mut window = self.0.lock().unwrap();
        let Window::Unmapped(waiting) = &mut *window else { return };
        if let Some(activate) = activate { std::mem::take(waiting).into_iter().for_each(|token| activate(token)); }
        *window = Window::Mapping(activate.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Launches {
        pub(crate) fn waiting(&self) -> Vec<String> {
            match &*self.0.lock().unwrap() {
                Window::Unmapped(waiting) => waiting.clone(),
                Window::Mapping(_) => Vec::new(),
            }
        }
    }

    #[test]
    fn an_x11_display_outside_a_wayland_session_counts_as_x11() {
        let x11 = |vars: &[(&str, &str)]| is_x11(|name| vars.iter().find(|(key, _)| *key == name).map(|(_, value)| value.into()));
        assert!(x11(&[("DISPLAY", ":0")]) && x11(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "x11")]));
        assert!(!x11(&[("DISPLAY", ":0"), ("XDG_SESSION_TYPE", "wayland")]), "a Wayland session whose display was not passed on");
        assert!(!x11(&[]) && !x11(&[("DISPLAY", "")]), "no display at all");
    }

    #[test]
    fn the_newer_launch_variable_wins_and_empty_ones_are_skipped() {
        const EXPECTED: &str = "CAPY_TEST_LAUNCH_TOKEN";
        let Ok(expected) = std::env::var(EXPECTED) else {
            for (token, legacy, expected) in [("new", "old", "new"), ("", "old", "old"), ("", "", "")] {
                let result = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "launch::tests::the_newer_launch_variable_wins_and_empty_ones_are_skipped"])
                    .env("XDG_ACTIVATION_TOKEN", token).env("DESKTOP_STARTUP_ID", legacy).env(EXPECTED, expected).output().unwrap();
                assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
                assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            }
            return;
        };
        assert_eq!(launch_token(), Some(expected).filter(|token| !token.is_empty()));
    }
}
