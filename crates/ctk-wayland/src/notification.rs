use std::collections::HashMap;
use std::time::Duration;

use zbus::blocking::{Proxy, connection::Builder};
use zbus::zvariant::Value;

use crate::file_chooser::{DESKTOP, PATH};

const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
const CRITICAL: u8 = 2;
const UNTIL_DISMISSED: i32 = 0;

pub fn notify(app_name: &str, icon: &str, title: &str, body: &str) -> Result<(), String> {
    let show = || {
        let connection = Builder::session()?.method_timeout(Duration::from_secs(10)).build()?;
        let hints = HashMap::from([("urgency", Value::from(CRITICAL))]);
        let shown: zbus::Result<u32> = Proxy::new(&connection, NOTIFICATIONS, NOTIFICATIONS_PATH, NOTIFICATIONS)?
            .call("Notify", &(app_name, 0u32, icon, title, body, Vec::<&str>::new(), hints, UNTIL_DISMISSED));
        if shown.is_ok() { return Ok(()); }
        let notification = HashMap::from([("title", Value::from(title)), ("body", Value::from(body)), ("priority", Value::from("urgent"))]);
        Proxy::new(&connection, DESKTOP, PATH, "org.freedesktop.portal.Notification")?.call("AddNotification", &("startup", notification))
    };
    show().map_err(|error: zbus::Error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Sender, channel};
    use zbus::zvariant::OwnedValue;

    type Shown = (&'static str, String, String, OwnedValue);

    struct Daemon(Sender<Shown>);

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Daemon {
        #[allow(clippy::too_many_arguments)]
        fn notify(&self, app: String, _replaces: u32, _icon: String, title: String, body: String, _actions: Vec<String>, mut hints: HashMap<String, OwnedValue>, timeout: i32) -> u32 {
            assert_eq!((app.as_str(), timeout, hints.len()), ("Capy Canvas", UNTIL_DISMISSED, 1), "a desktop-entry hint would remove the message when the sender exits");
            self.0.send(("daemon", title, body, hints.remove("urgency").unwrap())).unwrap();
            1
        }
    }

    struct Portal(Sender<Shown>);

    #[zbus::interface(name = "org.freedesktop.portal.Notification")]
    impl Portal {
        fn add_notification(&self, _id: String, mut notification: HashMap<String, OwnedValue>) {
            let mut text = |key| String::try_from(notification.remove(key).unwrap()).unwrap();
            let (title, body) = (text("title"), text("body"));
            self.0.send(("portal", title, body, notification.remove("priority").unwrap())).unwrap();
        }
    }

    #[test]
    fn a_notification_goes_to_the_desktop_or_else_through_the_portal() {
        if crate::file_chooser::tests::run_in_private_dbus("CAPY_TEST_NOTIFICATION", "notification::tests::a_notification_goes_to_the_desktop_or_else_through_the_portal") {
            return;
        }
        let (sender, shown) = channel();
        let service = Builder::session().unwrap().name(NOTIFICATIONS).unwrap().name(DESKTOP).unwrap()
            .serve_at(PATH, Portal(sender.clone())).unwrap().build().unwrap();
        let show = || {
            notify("Capy Canvas", "art.capycanvas.CapyCanvas", "Title", "Body").unwrap();
            shown.try_recv().unwrap()
        };
        assert_eq!(show(), ("portal", "Title".into(), "Body".into(), Value::from("urgent").try_into().unwrap()));
        service.object_server().at(NOTIFICATIONS_PATH, Daemon(sender)).unwrap();
        assert_eq!(show(), ("daemon", "Title".into(), "Body".into(), Value::from(CRITICAL).try_into().unwrap()));
    }
}
