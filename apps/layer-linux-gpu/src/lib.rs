use ctk_wayland::{Connection, Launches, WaylandEmbeddedSurface, WaylandRuntimePlatform};
use layer_linux_common::wayland::Parent;
use layer_ui::ScreenInfo;
use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices, wayland_pen_device_info};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use layer_ui_owner::app;

struct LinuxHostServices;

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

fn lists_desktop(current_desktops: &str, name: &str) -> bool {
    current_desktops.split(':').any(|desktop| desktop.eq_ignore_ascii_case(name))
}

fn preferred_window_control_order() -> Option<layer_ui_owner::WindowControlOrder> {
    use layer_ui_owner::WindowControlOrder;
    let parse = |value: String| WindowControlOrder::from_decoration_layout(&value);
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    gtk_settings_string("gtk-decoration-layout").and_then(parse)
        .or_else(|| portal_setting_string("org.gnome.desktop.wm.preferences", "button-layout", std::time::Duration::from_secs(3)).and_then(parse))
        .or_else(|| lists_desktop(&desktops, "GNOME").then(|| gsettings_string("org.gnome.desktop.wm.preferences", "button-layout").and_then(parse)).flatten())
        .or_else(|| lists_desktop(&desktops, "KDE").then_some(WindowControlOrder::RIGHT))
}

impl HostServices for LinuxHostServices {
    fn init_process(&self) {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        layer_linux_common::heap::cap_arenas();
        layer_linux_common::storage::clear_temporary_files();
    }

    fn window_control_order(&self) -> Option<layer_ui_owner::WindowControlOrder> {
        preferred_window_control_order()
    }

    fn system_status(&self) -> Option<layer_ui_owner::SystemStatus> {
        let preference = portal_clock_preference();
        Some(layer_ui_owner::SystemStatus {
            clock_text: Some(layer_linux_common::system_status::local_clock(preference.as_deref())?),
            battery: layer_linux_common::system_status::power::read(Path::new("/sys/class/power_supply")),
        })
    }

    fn canvas_platform(&self) -> layer_linux_common::canvas::CanvasPlatform {
        layer_linux_common::canvas::platform()
    }

    fn storage_roots(&self) -> Result<Option<layer_ui_owner::StorageRoots>, String> {
        layer_linux_common::storage::installation_roots().map(Option::<&_>::cloned)
    }

    fn settings_store(&self) -> Result<Option<layer_ui_owner::SettingsStore>, String> {
        layer_linux_common::storage::installation_roots().map(|roots| roots.map(|r| layer_ui_owner::SettingsStore::file(r.settings())))
    }

    fn workspace_store(&self) -> Option<layer_ui_owner::HostStore> {
        layer_linux_common::storage::workspaces().and_then(|dir| layer_ui_owner::HostStore::shared(dir).ok())
    }

    fn device_fonts(&self) -> Option<layer_ui_owner::DeviceFonts> {
        Some(layer_ui_owner::DeviceFonts)
    }

    fn packaged_files(&self) -> Option<layer_ui_owner::PackagedFiles> {
        let exe = std::env::current_exe().ok()?;
        let root = exe.parent()?.parent()?.join("share/capycanvas");
        Some(layer_ui_owner::PackagedFiles::from_directory(root))
    }

    fn photo_decoder(&self) -> layer_ui_owner::PhotoDecoder {
        |input, limits, cancelled| layer_linux_common::photo_reader::read(input, limits, cancelled)
    }

    fn photo_layers_decoder(&self) -> layer_ui_owner::PhotoLayeredDecoder {
        |input, limits, cancelled| layer_linux_common::photo_reader::read_layers(input, limits, cancelled)
    }

    fn photo_preview_decoder(&self) -> layer_ui_owner::PhotoPreviewDecoder {
        |input, limits, cancelled| layer_linux_common::photo_reader::preview(input, limits, cancelled)
    }

    fn downloads_dir(&self) -> Option<PathBuf> {
        layer_linux_common::storage::downloads()
    }

    fn gallery_backend(&self, roots: Option<&layer_ui_owner::StorageRoots>) -> Option<Arc<dyn layer_ui_owner::GalleryBackend>> {
        let roots = roots?;
        let folders = layer_linux_common::storage::gallery_roots(roots);
        let cache = layer_ui_owner::ThumbnailCache::new(roots.thumbnails());
        Some(Arc::new(layer_ui_owner::NativeGalleryBackend::new(folders, cache).with_trash_root(roots.gallery_trash())))
    }

    fn watch_gallery(
        &self,
        roots: &[PathBuf],
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Box<dyn Send + Sync>> {
        layer_linux_common::gallery_watch::watch(roots, wake)
    }
}

pub fn explain_x11_session() {
    let (_, localization) = layer_ui_owner::saved_launch_settings(&LinuxHostServices, &ctk_wayland::preferred_languages());
    let [title, body] = layer_ui::x11_unsupported(&localization);
    eprintln!("{title}\n{body}");
    if let Err(error) = ctk_wayland::notify(localization.language().app_name(), layer_linux_common::storage::APP_ID, &title, &body) {
        eprintln!("Showing this as a notification failed: {error}");
    }
}

pub fn launch_app(app_id: &str, initial_size: [u32; 2], connection: Connection, launches: Launches) -> Result<GpuApp, String> {
    GpuApp::launch_with_platform(
        app_id,
        initial_size,
        Arc::new(LinuxHostServices),
        Box::new(WaylandRuntimePlatform { connection, launches }),
        |embedded: WaylandEmbeddedSurface| {
            let parent = Parent::window(embedded.display_ptr, embedded.surface_ptr)?;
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
mod native_settings_tests {
    #[test]
    fn gtk_settings_preserve_empty_and_one_sided_decoration_layouts() {
        for layout in ["close:", ":close", ":", ""] {
            let contents = format!("[Settings]\ngtk-decoration-layout={layout}\n");
            assert_eq!(super::gtk_setting_from_contents(&contents, "gtk-decoration-layout"), Some(layout.to_owned()));
        }
    }

    #[test]
    fn the_desktop_defaults_follow_every_name_in_xdg_current_desktop() {
        for (desktops, gnome, kde) in [("GNOME", true, false), ("ubuntu:GNOME", true, false), ("KDE", false, true), ("kde", false, true), ("", false, false), ("X-Cinnamon", false, false)] {
            assert_eq!((super::lists_desktop(desktops, "GNOME"), super::lists_desktop(desktops, "KDE")), (gnome, kde), "{desktops}");
        }
    }
}

#[cfg(test)]
mod desktop_entry_tests {
    #[test]
    fn desktop_entry_opens_the_released_file_types_and_every_launched_file() {
        let entry = |text: &'static str, key: &str| text.lines().find_map(|line| line.strip_prefix(key)).unwrap();
        let gpu = include_str!("../art.capycanvas.CapyCanvas.Devel.desktop");
        let mime = entry(gpu, "MimeType=");
        assert_eq!(mime, entry(include_str!("../art.capycanvas.CapyCanvas.desktop"), "MimeType="));
        assert!(mime.contains("image/vnd.adobe.photoshop;"));
        assert!(mime.contains("application/x-clip-studio-paint;"));
        assert!(mime.contains("application/x-procreate;"));
        assert!(include_str!("../art.capycanvas.CapyCanvas.xml").contains("*.psb"));
        assert!(include_str!("../art.capycanvas.CapyCanvas.xml").contains("*.clip"));
        assert!(include_str!("../art.capycanvas.CapyCanvas.xml").contains("*.procreate"));
        assert!(entry(gpu, "Exec=").ends_with(" %F"));
    }
}

#[cfg(test)]
fn launch_drawing(app_id: &str, initial_size: [u32; 2]) -> Result<GpuApp, String> {
    let connection = Connection::connect_to_env().map_err(|error| error.to_string())?;
    let app = launch_app(app_id, initial_size, connection, Launches::new(None))?;
    layer_ui_driver::protocol::open_new_drawing(&app, std::time::Duration::from_secs(60))?;
    Ok(app)
}

#[cfg(test)]
mod a11y_tests;
#[cfg(test)]
mod multilayer_smoke_tests;
#[cfg(test)]
mod resize_tests;

#[cfg(test)]
#[test]
#[ignore = "private Mutter; workspace-motion.sh gpu-wayland --native-test=native_touch_delivery"]
fn native_touch_delivery() {
    layer_ui_driver::touch_delivery::run_native_touch_delivery(launch_drawing);
}

#[cfg(test)]
#[test]
#[ignore = "private Mutter; workspace-motion.sh gpu-wayland --native-test=native_trackpad_glide"]
fn native_trackpad_glide() {
    layer_ui_driver::touch_delivery::run_native_trackpad_glide(launch_drawing);
}

#[cfg(test)]
mod bench_chain_tests {
    use layer_ui_driver::bench_chain;

    #[test]
    #[ignore = "bench_gtk.py: private 120 Hz Wayland display and hardware GPU"]
    fn native_bench_chain() {
        bench_chain::run_native_bench_chain(layer_linux_common::storage::APP_ID, crate::launch_drawing);
    }

    #[test]
    #[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --tablet --native-test=native_pen_contact_crosses_panel_without_stall"]
    fn native_pen_contact_crosses_panel_without_stall() {
        bench_chain::run_native_pen_contact_crosses_panel_without_stall(
            layer_linux_common::storage::APP_ID,
            crate::launch_drawing,
        );
    }

    #[test]
    #[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --tablet --native-test=native_l1a_workspace_motion"]
    fn native_l1a_workspace_motion() {
        bench_chain::run_native_l1a_workspace_motion(
            layer_linux_common::storage::APP_ID,
            crate::launch_drawing,
        );
    }

    #[test]
    #[ignore = "private 120 Hz Mutter; workspace-motion.sh gpu-wayland --tablet --native-test=native_l1b_widgets_motion"]
    fn native_l1b_widgets_motion() {
        bench_chain::run_native_l1b_widgets_motion(
            layer_linux_common::storage::APP_ID,
            crate::launch_drawing,
        );
    }

    #[test]
    #[ignore = "isolated 120 Hz Mutter L1e GPU inventory and side-by-side capture"]
    fn native_l1e_gpu_inventory_and_captures() {
        bench_chain::run_native_l1e_gpu_inventory_and_captures(crate::launch_drawing);
    }

    #[test]
    #[ignore = "Wayland/GPU; private 120 Hz Mutter display with RemoteInput"]
    fn native_hdr_picker_intensity_shape_and_input() {
        bench_chain::run_native_hdr_picker_intensity_shape_and_input(crate::launch_drawing);
    }

    #[test]
    #[ignore = "Wayland/GPU; private 120 Hz Mutter L1d popup, tooltip, IBus CJK rename, curves scrub, 10x CPU"]
    fn native_l1d_popup_ime_ibus_and_scrub() {
        bench_chain::run_native_l1d_popup_ime_ibus_and_scrub(crate::launch_drawing);
    }
}
