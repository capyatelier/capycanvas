use std::collections::HashMap;
use std::sync::Weak;

use ctk_runtime::services::{SystemSettings, SystemSettingsSource};
use futures_lite::{StreamExt, future};
use zbus::{Connection, Proxy, zvariant::{OwnedValue, Value}};

use crate::file_chooser::{DESKTOP, PATH};

const APPEARANCE: &str = "org.freedesktop.appearance";
const INTERFACE: &str = "org.gnome.desktop.interface";
const MOUSE: &str = "org.gnome.desktop.peripherals.mouse";

pub(crate) fn follow(source: Weak<SystemSettingsSource>) {
    let _ = std::thread::Builder::new().name("ctk-portal-settings".into()).spawn(move || {
        let _ = future::block_on(listen(&source));
    });
}

async fn listen(source: &Weak<SystemSettingsSource>) -> zbus::Result<()> {
    let connection = Connection::session().await?;
    let portal = Proxy::new(&connection, DESKTOP, PATH, "org.freedesktop.portal.Settings").await?;
    let mut changes = portal.receive_signal("SettingChanged").await?;
    let all: HashMap<String, HashMap<String, OwnedValue>> = portal.call("ReadAll", &(vec![APPEARANCE, INTERFACE, MOUSE],)).await?;
    let initial = all.iter().flat_map(|(namespace, values)| values.iter().map(move |(key, value)| (namespace.as_str(), key.as_str(), &**value)));
    if !publish(source, initial) { return Ok(()); }
    while let Some(change) = changes.next().await {
        let (namespace, key, value): (String, String, OwnedValue) = change.body().deserialize()?;
        if !publish(source, [(namespace.as_str(), key.as_str(), &*value)]) { break; }
    }
    Ok(())
}

fn publish<'v>(source: &Weak<SystemSettingsSource>, values: impl IntoIterator<Item = (&'v str, &'v str, &'v Value<'v>)>) -> bool {
    let Some(source) = source.upgrade() else { return false };
    let mut next = SystemSettings::clone(&source.current());
    for (namespace, key, value) in values { apply_portal_setting(&mut next, namespace, key, value); }
    source.publish(next);
    true
}

pub(crate) fn apply_portal_setting(settings: &mut SystemSettings, namespace: &str, key: &str, value: &Value<'_>) {
    match (namespace, key, innermost(value)) {
        (APPEARANCE, "color-scheme", Value::U32(scheme)) => settings.dark = match scheme { 1 => Some(true), 2 => Some(false), _ => None },
        (APPEARANCE, "accent-color", rgb) => settings.accent = portal_accent(rgb),
        (APPEARANCE, "contrast", Value::U32(contrast)) => settings.high_contrast = *contrast == 1,
        (INTERFACE, "enable-animations", Value::Bool(enabled)) => settings.reduced_motion = !enabled,
        (INTERFACE, "text-scaling-factor", Value::F64(factor)) if factor.is_finite() => settings.text_scale = factor.clamp(0.5, 3.0) as f32,
        (MOUSE, "drag-threshold", Value::I32(pixels)) => settings.drag_threshold = u32::try_from(*pixels).ok().filter(|&pixels| pixels > 0),
        _ => {}
    }
}

fn innermost<'r, 'v>(value: &'r Value<'v>) -> &'r Value<'v> {
    match value {
        Value::Value(inner) => innermost(inner),
        value => value,
    }
}

fn portal_accent(value: &Value<'_>) -> Option<[u8; 3]> {
    let Value::Structure(rgb) = value else { return None };
    let [Value::F64(r), Value::F64(g), Value::F64(b)] = rgb.fields() else { return None };
    let rgb = [*r, *g, *b];
    rgb.iter().all(|channel| (0.0..=1.0).contains(channel)).then(|| rgb.map(|channel| (channel * 255.0).round() as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, mpsc};
    use std::time::Duration;
    use zbus::object_server::SignalEmitter;

    fn applied(namespace: &str, key: &str, value: Value<'_>) -> SystemSettings {
        let mut settings = SystemSettings::default();
        apply_portal_setting(&mut settings, namespace, key, &value);
        settings
    }

    #[test]
    fn act_t_the_desktop_drag_threshold_reaches_the_touch_policy_settings() {
        assert_eq!(applied(MOUSE, "drag-threshold", Value::I32(14)).drag_threshold, Some(14));
        assert_eq!(applied(MOUSE, "drag-threshold", Value::I32(0)).drag_threshold, None);
    }

    #[test]
    fn d8_portal_color_scheme_and_accent_give_the_system_appearance() {
        assert_eq!(applied(APPEARANCE, "color-scheme", Value::U32(1)).dark, Some(true));
        assert_eq!(applied(APPEARANCE, "color-scheme", Value::U32(2)).dark, Some(false));
        assert_eq!(applied(APPEARANCE, "color-scheme", Value::U32(0)).dark, None);
        assert_eq!(applied(APPEARANCE, "color-scheme", Value::Value(Box::new(Value::U32(1)))).dark, Some(true), "Read wraps the value twice");
        assert_eq!(applied(APPEARANCE, "accent-color", Value::from((0.2078, 0.5176, 0.8941))).accent, Some([53, 132, 228]));
        assert_eq!(applied(APPEARANCE, "accent-color", Value::from((1.2, 0.5, 0.5))).accent, None, "out-of-range colors leave the accent unset");
        assert_eq!(applied(INTERFACE, "color-scheme", Value::U32(1)).dark, None);
    }

    #[test]
    fn d5_portal_contrast_preference_gives_high_contrast() {
        assert!(applied(APPEARANCE, "contrast", Value::U32(1)).high_contrast);
        assert!(!applied(APPEARANCE, "contrast", Value::U32(0)).high_contrast);
    }

    #[test]
    fn d7_disabled_animations_give_reduced_motion() {
        assert!(applied(INTERFACE, "enable-animations", Value::Bool(false)).reduced_motion);
        assert!(!applied(INTERFACE, "enable-animations", Value::Bool(true)).reduced_motion);
    }

    #[test]
    fn d6_text_scaling_factor_gives_the_text_scale() {
        assert_eq!(applied(INTERFACE, "text-scaling-factor", Value::F64(1.25)).text_scale, 1.25);
        assert_eq!(applied(INTERFACE, "text-scaling-factor", Value::F64(9.0)).text_scale, 3.0);
        assert_eq!(applied(INTERFACE, "text-scaling-factor", Value::F64(f64::NAN)).text_scale, 1.0);
    }

    struct Portal;

    #[zbus::interface(name = "org.freedesktop.portal.Settings")]
    impl Portal {
        fn read_all(&self, namespaces: Vec<String>) -> HashMap<String, HashMap<String, OwnedValue>> {
            assert_eq!(namespaces, [APPEARANCE, INTERFACE, MOUSE]);
            HashMap::from([(APPEARANCE.to_owned(), HashMap::from([("color-scheme".to_owned(), OwnedValue::from(1u32))]))])
        }

        #[zbus(signal)]
        async fn setting_changed(emitter: &SignalEmitter<'_>, namespace: &str, key: &str, value: Value<'_>) -> zbus::Result<()>;
    }

    #[test]
    fn portal_settings_publish_at_launch_and_on_change() {
        const PRIVATE_BUS: &str = "CAPY_TEST_SETTINGS_PORTAL";
        if std::env::var_os(PRIVATE_BUS).is_none() {
            let result = std::process::Command::new("dbus-run-session").arg("--").arg(std::env::current_exe().unwrap())
                .args(["--exact", "portal_settings::tests::portal_settings_publish_at_launch_and_on_change"])
                .env(PRIVATE_BUS, "1").output().unwrap();
            assert!(result.status.success(), "{} {}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
            assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
            return;
        }
        let service = future::block_on(zbus::connection::Builder::session().unwrap().name(DESKTOP).unwrap()
            .serve_at(PATH, Portal).unwrap().build()).unwrap();
        let source = Arc::new(SystemSettingsSource::default());
        let (changed, published) = mpsc::channel();
        source.subscribe(Arc::new(move || changed.send(()).unwrap()));
        follow(Arc::downgrade(&source));
        published.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(source.current().dark, Some(true));
        let emitter = SignalEmitter::new(&service, PATH).unwrap();
        future::block_on(Portal::setting_changed(&emitter, APPEARANCE, "contrast", Value::U32(1))).unwrap();
        published.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!((source.current().dark, source.current().high_contrast), (Some(true), true));
    }
}
