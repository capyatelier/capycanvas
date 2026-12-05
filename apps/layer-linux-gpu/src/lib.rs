use ctk_wayland::{WaylandEmbeddedSurface, WaylandRuntimePlatform};
use layer_linux_common::wayland::Parent;
use layer_ui::{DocumentLocation, ImportIntent, ImportOutcome, ScreenInfo};
use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices, wayland_pen_device_info};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub use layer_ui_owner::app;

mod save_file;

#[derive(Default)]
struct LinuxHostServices { portal_parent: std::sync::OnceLock<String> }

fn portal_setting_string(namespace: &str, key: &str, timeout: std::time::Duration) -> Option<String> {
    let connection = zbus::blocking::connection::Builder::session().ok()?
        .method_timeout(timeout).build().ok()?;
    let settings = zbus::blocking::Proxy::new(
        &connection, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    ).ok()?;
    let value: zbus::zvariant::OwnedValue =
        settings.call("ReadOne", &(namespace, key)).ok()?;
    let text: &str = (&value).try_into().ok()?;
    Some(text.to_owned())
}

fn portal_interface_string(key: &str, timeout: std::time::Duration) -> Option<String> {
    portal_setting_string("org.gnome.desktop.interface", key, timeout).filter(|text| !text.trim().is_empty())
}

fn portal_clock_preference() -> Option<String> {
    portal_interface_string("clock-format", std::time::Duration::from_secs(3)).filter(|preference| matches!(preference.as_str(), "12h" | "24h"))
}

fn gtk_setting_from_contents(contents: &str, setting: &str) -> Option<String> {
    contents.lines().filter_map(|line| line.split_once('=')).find_map(|(key, value)|
        (key.trim() == setting).then(|| value.trim().to_owned()))
}

fn gtk_settings_string(setting: &str) -> Option<String> {
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    config.and_then(|c| std::fs::read_to_string(c.join("gtk-4.0/settings.ini")).ok())
        .and_then(|s| gtk_setting_from_contents(&s, setting))
        .or_else(|| std::fs::read_to_string("/etc/gtk-4.0/settings.ini").ok()
            .and_then(|s| gtk_setting_from_contents(&s, setting)))
}

fn gsettings_string(namespace: &str, key: &str) -> Option<String> {
    let output = std::process::Command::new("gsettings").args(["get", namespace, key]).output().ok()?;
    if !output.status.success() { return None; }
    let value = std::str::from_utf8(&output.stdout).ok()?.trim();
    Some(value.strip_prefix("'")?.strip_suffix("'")?.to_owned())
}

fn preferred_window_control_order() -> Option<layer_ui_owner::WindowControlOrder> {
    use layer_ui_owner::WindowControlOrder;
    let parse = |value: String| WindowControlOrder::from_decoration_layout(&value);
    gtk_settings_string("gtk-decoration-layout").and_then(parse)
        .or_else(|| portal_setting_string("org.gnome.desktop.wm.preferences", "button-layout", std::time::Duration::from_secs(3)).and_then(parse))
        .or_else(|| {
            std::env::var("XDG_CURRENT_DESKTOP").ok()?.split(':')
                .any(|name| name.eq_ignore_ascii_case("GNOME")).then_some(())?;
            gsettings_string("org.gnome.desktop.wm.preferences", "button-layout").and_then(parse)
        })
}

fn preferred_gtk_ui_font() -> Option<String> {
    portal_interface_string("font-name", std::time::Duration::from_millis(250))
        .or_else(|| gtk_settings_string("gtk-font-name").filter(|value| !value.is_empty()))
        .or_else(|| gsettings_string("org.gnome.desktop.interface", "font-name").filter(|value| !value.is_empty()))
}

impl HostServices for LinuxHostServices {
    fn choose_save_file(&self, title: &str, suggested_name: &str) -> Result<Option<PathBuf>, String> {
        save_file::choose(self.portal_parent.get().map(String::as_str).unwrap_or(""), title, suggested_name)
    }
    fn init_process(&self) {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        layer_linux_common::heap::cap_arenas();
        layer_linux_common::storage::clear_temporary_files();
    }

    fn preferred_ui_font(&self) -> Option<String> { preferred_gtk_ui_font() }

    fn window_control_order(&self) -> Option<layer_ui_owner::WindowControlOrder> {
        preferred_window_control_order()
    }

    fn system_status(&self) -> Option<(layer_ui_owner::SystemStatus, std::time::Duration)> {
        let preference = portal_clock_preference();
        let (clock, delay) = layer_linux_common::system_status::local_clock(preference.as_deref())?;
        Some((layer_ui_owner::SystemStatus {
            clock_text: Some(clock),
            battery: layer_linux_common::system_status::power::read(Path::new("/sys/class/power_supply")),
        }, delay))
    }

    fn canvas_platform(&self) -> layer_linux_common::canvas::CanvasPlatform {
        layer_linux_common::canvas::platform()
    }

    fn workspaces_dir(&self) -> Option<PathBuf> {
        layer_linux_common::storage::workspaces().map(Path::to_path_buf)
    }

    fn import_photo(
        &self,
        path: &Path,
        policy: layer_ui::PhotoOpenPolicy,
        localization: &layer_ui::Localizer,
    ) -> Result<(layer_core::Document, Option<DocumentLocation>), String> {
        let cancelled = Arc::new(AtomicBool::new(false));
        let file = layer_linux_common::files::reader::cancellable_file(path, cancelled.clone())
            .map_err(|e| e.to_string())?;
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Photo".into());
        let outcome = layer_ui::read_import_with_decoder(
            file,
            ImportIntent::Open,
            policy,
            layer_ui::photo_name(&file_name, localization),
            Default::default(),
            layer_ui::photo_decode_limits(),
            &cancelled,
            layer_linux_common::photo_reader::read,
        )
        .map_err(|e| e.to_string())?;
        let imported = match outcome {
            ImportOutcome::Editable(imported) => imported,
            ImportOutcome::Package(_) => return Err("Unsupported preserved package in L0".into()),
        };
        let location = imported.source.adoption_location(Some(DocumentLocation {
            uri: format!("file://{}", path.display()),
            name: file_name,
        }));
        Ok((imported.project, location))
    }
}

pub fn launch_app(app_id: &str, initial_size: [u32; 2]) -> Result<GpuApp, String> {
    let services = Arc::new(LinuxHostServices::default());
    GpuApp::launch_with_platform(
        app_id,
        initial_size,
        services.clone(),
        Box::new(WaylandRuntimePlatform),
        |embedded: WaylandEmbeddedSurface| {
            if let Some(handle) = embedded.exported_toplevel {
                let _ = services.portal_parent.set(format!("wayland:{handle}"));
            }
            let parent = Parent::from_raw(embedded.display_ptr, embedded.surface_ptr)?
                .with_managed_opaque_region()
                .with_viewport_crop();
            let screen = embedded.screen_extent.map(|extent| ScreenInfo {
                extent,
                ppi: embedded.screen_ppi,
            });
            Ok(CanvasHostInit {
                parent: Arc::new(parent),
                surface_lease: embedded.surface_lease,
                screen,
                pen_info_fn: Arc::new(wayland_pen_device_info),
            })
        },
    )
}

#[cfg(test)]
mod native_font_tests {
    #[test]
    fn gtk_font_setting_keeps_the_full_native_description() {
        assert_eq!(super::gtk_setting_from_contents("[Settings]\ngtk-font-name = Noto Sans Display Semi-Bold 12\n", "gtk-font-name"), Some("Noto Sans Display Semi-Bold 12".to_owned()));
        assert_eq!(super::gtk_setting_from_contents("[Settings]\ngtk-font-name=\n", "gtk-font-name"), Some(String::new()));
        assert_eq!(super::gtk_setting_from_contents("#gtk-font-name=Ignored 11\n", "gtk-font-name"), None);
        for layout in ["close:", ":close", ":", ""] {
            let contents = format!("[Settings]\ngtk-decoration-layout={layout}\n");
            assert_eq!(super::gtk_setting_from_contents(&contents, "gtk-decoration-layout"), Some(layout.to_owned()));
        }
    }
}

#[cfg(test)]
mod a11y_tests;
#[cfg(test)]
mod resize_tests;

#[cfg(test)]
mod bench_chain_tests {
    use layer_ui_driver::bench_chain;

    #[test]
    #[ignore = "bench_gtk.py --host=gpu-wayland: private 120 Hz Wayland display and hardware GPU"]
    fn native_bench_chain() {
        bench_chain::run_native_bench_chain(layer_linux_common::storage::APP_ID, crate::launch_app);
    }

    #[test]
    #[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --tablet --native-test=native_pen_contact_crosses_panel_without_stall"]
    fn native_pen_contact_crosses_panel_without_stall() {
        bench_chain::run_native_pen_contact_crosses_panel_without_stall(
            layer_linux_common::storage::APP_ID,
            crate::launch_app,
        );
    }

    #[test]
    #[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --tablet --native-test=native_l1a_workspace_motion"]
    fn native_l1a_workspace_motion() {
        bench_chain::run_native_l1a_workspace_motion(
            layer_linux_common::storage::APP_ID,
            crate::launch_app,
        );
    }

    #[test]
    #[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --tablet --native-test=native_l1b_widgets_motion"]
    fn native_l1b_widgets_motion() {
        bench_chain::run_native_l1b_widgets_motion(
            layer_linux_common::storage::APP_ID,
            crate::launch_app,
        );
    }

    #[test]
    #[ignore = "isolated 120 Hz Mutter L1e GPU inventory and side-by-side capture"]
    fn native_l1e_gpu_inventory_and_captures() {
        bench_chain::run_native_l1e_gpu_inventory_and_captures(crate::launch_app);
    }

    #[test]
    #[ignore = "Wayland/GPU; private 120 Hz Mutter display with RemoteInput"]
    fn native_hdr_picker_intensity_shape_and_input() {
        bench_chain::run_native_hdr_picker_intensity_shape_and_input(crate::launch_app);
    }

    #[test]
    #[ignore = "Wayland/GPU; private 120 Hz Mutter L1d popup, tooltip, IBus CJK rename, curves scrub, 10x CPU"]
    fn native_l1d_popup_ime_ibus_and_scrub() {
        bench_chain::run_native_l1d_popup_ime_ibus_and_scrub(crate::launch_app);
    }
}
