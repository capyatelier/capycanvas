#[cfg(target_vendor = "apple")]
pub mod canvas;
#[cfg(target_os = "macos")]
mod menu_bar;

#[cfg(target_vendor = "apple")]
mod host {
    use crate::canvas::{self, MetalCanvasParent};
    use ctk_apple::{AppleEmbeddedSurface, AppleRuntimePlatform};
    use layer_host::storage::StorageRoots;
    use layer_ui::{Platform, ScreenInfo};
    use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices, WindowControlOrder};
    use std::path::PathBuf;
    use std::sync::{Arc, OnceLock, mpsc};
    use std::time::Duration;

    pub const APP_ID: &str = layer_host::StorageIdentity::APPLE.chosen(cfg!(feature = "release-identity"));
    pub const DEFAULT_INITIAL_SIZE: [u32; 2] = [1280, 860];

    fn storage() -> Result<&'static StorageRoots, String> {
        static ROOTS: OnceLock<Result<StorageRoots, String>> = OnceLock::new();
        ROOTS.get_or_init(|| StorageRoots::resolve(|| {
            let library = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library")).ok_or("HOME is not set")?;
            let support = library.join("Application Support").join(APP_ID);
            Ok(StorageRoots {
                config: support.clone(),
                data: support.clone(),
                state: support.join("State"),
                cache: library.join("Caches").join(APP_ID),
                temp: std::env::temp_dir().join(APP_ID),
            })
        })).as_ref().map_err(Clone::clone)
    }

    struct AppleHostServices;

    impl HostServices for AppleHostServices {
        fn init_process(&self) {
            if let Ok(roots) = storage() {
                let _ = roots.clear_temp();
            }
        }


        fn platform(&self) -> Platform {
            if cfg!(target_os = "ios") { Platform::Ios } else { Platform::Mac }
        }

        fn window_control_order(&self) -> Option<WindowControlOrder> {
            WindowControlOrder::from_decoration_layout("")
        }

        fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform {
            canvas::platform()
        }

        fn workspace_store(&self) -> Option<layer_ui_owner::HostStore> {
            storage().ok().and_then(|roots| layer_ui_owner::HostStore::shared(&roots.workspaces()).ok())
        }

        fn storage_roots(&self) -> Result<Option<StorageRoots>, String> {
            storage().map(|roots| Some(roots.clone()))
        }

        fn settings_store(&self) -> Result<Option<layer_ui_owner::SettingsStore>, String> {
            storage().map(|roots| Some(layer_ui_owner::SettingsStore::file(roots.settings())))
        }
    }

    fn pen_device_info(device: &content_input::InputDevice) -> Arc<layer_ui::PenDeviceInfo> {
        let identity = &device.identity;
        Arc::new(layer_ui::PenDeviceInfo {
            id: device.id,
            key: if cfg!(target_os = "ios") {
                "apple:pencil".into()
            } else {
                crate::appkit_pen_key(identity.vendor, identity.hardware_id, identity.serial)
            },
            label: String::new(),
            native_to_surface: layer_core::TiltAxes::aligned(device.tilt_frame),
        })
    }

    pub fn launch_app(app_id: &str, initial_size: [u32; 2]) -> Result<GpuApp, String> {
        let app = GpuApp::launch_with_platform(
            app_id,
            initial_size,
            Arc::new(AppleHostServices),
            Box::new(AppleRuntimePlatform),
            |embedded: AppleEmbeddedSurface| {
                let parent = MetalCanvasParent::from_embedded(&embedded)?;
                Ok(CanvasHostInit {
                    parent: Arc::new(parent),
                    surface_lease: embedded.surface_lease,
                    screen: embedded.screen_extent.map(|extent| ScreenInfo {
                        extent,
                        ppi: embedded.screen_ppi.map(|ppi| ppi.round().max(1.0) as u32),
                    }),
                    pen_info_fn: Arc::new(pen_device_info),
                })
            },
        )?;
        #[cfg(target_os = "macos")]
        ctk_apple::install_menu_bar(Arc::new(crate::menu_bar::ApplicationMenuBar::new(Arc::clone(&app.shared), app.owner.clone())));
        Ok(app)
    }

    fn run_launched() {
        let app = match launch_app(APP_ID, DEFAULT_INITIAL_SIZE) {
            Ok(app) => app,
            Err(err) => {
                eprintln!("Failed to launch Capy Canvas GPU UI: {err}");
                std::process::exit(1);
            }
        };
        if let Err(err) = app.wait_configured(Duration::from_secs(30)) {
            eprintln!("{err}");
        }
        let (open_tx, open_rx) = mpsc::channel::<Vec<PathBuf>>();
        ctk_apple::on_opened_files(move |paths| {
            let _ = open_tx.send(paths);
        });
        while app.is_open() {
            if let Ok(paths) = open_rx.recv_timeout(Duration::from_millis(25)) {
                app.open_files(paths);
            }
        }
        app.close();
        ctk_apple::terminate_app();
    }

    pub fn run() -> Result<(), String> {
        ctk_apple::run_app(run_launched)
    }
}

#[cfg(target_vendor = "apple")]
pub use host::{APP_ID, DEFAULT_INITIAL_SIZE, launch_app, run};

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn appkit_pen_key(vendor: Option<u16>, unique: u64, serial: u64) -> String {
    let vendor = vendor.unwrap_or_default();
    match (unique, serial) {
        (0, 0) => "appkit:pen".into(),
        (0, serial) => format!("appkit:{vendor}:serial:{serial}"),
        (unique, _) => format!("appkit:{vendor}:tool:{unique}"),
    }
}

#[cfg(test)]
mod tests {
    fn values(plist: &str, key: &str) -> String {
        let after = plist.split_once(&format!("<key>{key}</key>")).map(|(_, rest)| rest).unwrap_or_default();
        after.split("<key>").next().unwrap_or_default().to_owned()
    }

    #[test]
    fn mob_4_macos_tablets_keep_the_shipped_per_pen_keys() {
        assert_eq!(super::appkit_pen_key(Some(0x56a), 0x8_0000_1234, 77), "appkit:1386:tool:34359743028");
        assert_eq!(super::appkit_pen_key(Some(0x56a), 0, 77), "appkit:1386:serial:77");
        assert_eq!(super::appkit_pen_key(None, 0, 0), "appkit:pen");
    }

    #[test]
    fn i_22_the_ios_bundle_runs_on_iphone_and_ipad_and_opens_capy_documents() {
        let ios = include_str!("../iOS/Info.plist");
        let family = values(ios, "UIDeviceFamily");
        assert!(family.contains("<integer>1</integer>") && family.contains("<integer>2</integer>"), "{family}");
        assert!(values(ios, "UISupportedInterfaceOrientations").contains("UIInterfaceOrientationLandscapeLeft"));
        for plist in [ios, include_str!("../macOS/Info.plist")] {
            assert!(plist.contains("<string>art.capycanvas.project</string>") && plist.contains("<key>CFBundleDocumentTypes</key>"));
            assert!(values(plist, "CFBundleLocalizations").contains("<string>ja</string>"));
        }
    }
}
