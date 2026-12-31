use std::collections::HashMap;
use std::process::Command;
use std::sync::mpsc::{Sender, channel};

use zbus::{blocking::connection::Builder, zvariant::OwnedValue};

struct Desktop(Sender<[String; 2]>);

#[zbus::interface(name = "org.freedesktop.Notifications")]
impl Desktop {
    #[allow(clippy::too_many_arguments)]
    fn notify(&self, _app: String, _replaces: u32, _icon: String, title: String, body: String, _actions: Vec<String>, _hints: HashMap<String, OwnedValue>, _timeout: i32) -> u32 {
        self.0.send([title, body]).unwrap();
        1
    }
}

#[test]
fn an_x11_session_shows_what_to_do_in_the_system_language_and_leaves_storage_alone() {
    const PRIVATE_BUS: &str = "CAPY_TEST_X11_SESSION";
    if std::env::var_os(PRIVATE_BUS).is_none() {
        let result = Command::new("dbus-run-session").arg("--").arg(std::env::current_exe().unwrap()).env(PRIVATE_BUS, "1").output().unwrap();
        assert!(result.status.success(), "{} {}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        return;
    }
    let (sender, shown) = channel();
    let _desktop = Builder::session().unwrap().name("org.freedesktop.Notifications").unwrap()
        .serve_at("/org/freedesktop/Notifications", Desktop(sender)).unwrap().build().unwrap();
    let storage = std::env::temp_dir().join(format!("capy-x11-session-{}", std::process::id()));
    let kept = storage.join("temp/kept");
    std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
    std::fs::write(&kept, "kept").unwrap();
    let launch = Command::new(env!("CARGO_BIN_EXE_layer-linux-gpu"))
        .env_remove("WAYLAND_DISPLAY").env_remove("WAYLAND_SOCKET").env_remove("LC_ALL").env_remove("LC_MESSAGES").env_remove("LANGUAGE")
        .env("DISPLAY", ":capy-test").env("XDG_SESSION_TYPE", "x11").env("LANG", "de_DE.UTF-8").env("CAPY_STORAGE_DIR", &storage)
        .output().unwrap();
    let [title, body] = shown.try_recv().unwrap_or_else(|_| panic!("no notification: {}", String::from_utf8_lossy(&launch.stderr)));
    assert_eq!(launch.status.code(), Some(1));
    assert_eq!(title, "Capy Canvas läuft noch nicht unter X11");
    assert!(body.contains("Wayland-Sitzung"), "{body}");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), "kept");
    assert_eq!(std::fs::read_dir(&storage).unwrap().count(), 1, "the refusal writes nothing");
    std::fs::remove_dir_all(&storage).unwrap();
}
