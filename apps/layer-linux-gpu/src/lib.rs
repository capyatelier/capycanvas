use ctk_wayland::{WaylandEmbeddedSurface, WaylandRuntimePlatform};
use layer_linux_common::wayland::Parent;
use layer_ui::{DocumentLocation, ImportIntent, ImportOutcome, ScreenInfo};
use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices, wayland_pen_device_info};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub use layer_ui_owner::app;

struct LinuxHostServices;

fn portal_clock_preference() -> Option<String> {
    let connection = zbus::blocking::connection::Builder::session().ok()?
        .method_timeout(std::time::Duration::from_secs(3)).build().ok()?;
    let settings = zbus::blocking::Proxy::new(
        &connection, "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    ).ok()?;
    let value: zbus::zvariant::OwnedValue =
        settings.call("ReadOne", &("org.gnome.desktop.interface", "clock-format")).ok()?;
    let preference: &str = (&value).try_into().ok()?;
    matches!(preference, "12h" | "24h").then(|| preference.to_owned())
}

impl HostServices for LinuxHostServices {
    fn init_process(&self) {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        layer_linux_common::heap::cap_arenas();
        layer_linux_common::storage::clear_temporary_files();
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
    GpuApp::launch_with_platform(
        app_id,
        initial_size,
        Arc::new(LinuxHostServices),
        Box::new(WaylandRuntimePlatform),
        |embedded: WaylandEmbeddedSurface| {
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
