#[cfg(target_vendor = "apple")]
pub mod canvas;
#[cfg(target_os = "macos")]
mod menu_bar;

#[cfg(target_vendor = "apple")]
mod host {
    use crate::canvas::{self, MetalCanvasParent};
    use ctk_apple::{AppleCloudStatus, AppleEmbeddedSurface, AppleRuntimePlatform};
    use layer_host::gallery::{GalleryBackendError, GalleryFolderRoot};
    use layer_host::storage::StorageRoots;
    use layer_ui::gallery::{CloudState, FolderId, FolderRole, GalleryFolderKind};
    use layer_ui::{Platform, ScreenInfo};
    use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices, WindowControlOrder};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    pub const APP_ID: &str = layer_host::StorageIdentity::APPLE.chosen(cfg!(feature = "release-identity"), cfg!(feature = "bench"));
    pub const DEFAULT_INITIAL_SIZE: [u32; 2] = [1280, 860];

    #[cfg(feature = "bench")]
    fn thermal_reading() -> layer_ui_owner::bench::Thermal {
        match ctk_apple::thermal_state() {
            Some(state) => layer_ui_owner::bench::Thermal { state, cool: matches!(state, "nominal" | "fair") },
            None => layer_ui_owner::bench::Thermal::UNKNOWN,
        }
    }

    fn storage() -> Result<&'static StorageRoots, String> {
        static ROOTS: OnceLock<Result<StorageRoots, String>> = OnceLock::new();
        ROOTS.get_or_init(|| StorageRoots::resolve(|| {
            let library = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library")).ok_or("HOME is not set")?;
            let support = library.join("Application Support").join(APP_ID);
            Ok(StorageRoots::new(
                support.clone(),
                support.clone(),
                support.join("State"),
                library.join("Caches").join(APP_ID),
                std::env::temp_dir().join(APP_ID),
            ))
        })).as_ref().map_err(Clone::clone)
    }

    fn apple_cloud_state(path: &Path, _listed: Option<&std::fs::Metadata>) -> CloudState {
        match ctk_apple::probe_cloud_status(path) {
            AppleCloudStatus::Local => CloudState::Local,
            AppleCloudStatus::Evicted => CloudState::Evicted,
            AppleCloudStatus::Downloading => CloudState::Downloading { progress_permille: 0 },
            AppleCloudStatus::Uploading => CloudState::Uploading,
            AppleCloudStatus::Conflict => CloudState::Conflict,
        }
    }

    fn apple_start_download(path: &Path) -> Result<(), GalleryBackendError> {
        ctk_apple::start_cloud_download(path).map_err(GalleryBackendError::Io)
    }

    fn apple_local_documents(docs: PathBuf) -> (PathBuf, GalleryFolderKind) {
        #[cfg(target_os = "ios")]
        {
            let kind = if ctk_apple::is_ipad() { GalleryFolderKind::OnMyIPad } else { GalleryFolderKind::OnMyIPhone };
            (docs, kind)
        }
        #[cfg(target_os = "macos")]
        {
            (docs.join("Capy Canvas"), GalleryFolderKind::Documents { folder_name: None })
        }
    }

    fn apple_gallery_roots(roots: &StorageRoots) -> Vec<GalleryFolderRoot> {
        if let Some(override_dir) = roots.test_gallery_override() {
            let mut out = vec![GalleryFolderRoot {
                id: FolderId::primary(),
                role: FolderRole::Primary,
                kind: GalleryFolderKind::Documents { folder_name: None },
                path: override_dir.clone(),
                access_override: None,
            }];
            let fallback = roots.fallback_gallery();
            if fallback != override_dir {
                out.push(GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: FolderRole::Fallback,
                    kind: GalleryFolderKind::OnDevice,
                    path: fallback,
                    access_override: None,
                });
            }
            return out;
        }
        let (local_docs, local_kind) = std::env::var_os("HOME")
            .map(|home| apple_local_documents(PathBuf::from(home).join("Documents")))
            .unwrap_or_else(|| (roots.fallback_gallery(), GalleryFolderKind::OnDevice));
        const RELEASE_BUNDLE_ID: &str = "art.capycanvas.CapyCanvas";
        if let Some(icloud_docs) = ctk_apple::icloud_documents_dir(cfg!(feature = "release-identity"), RELEASE_BUNDLE_ID) {
            return vec![
                GalleryFolderRoot {
                    id: FolderId::primary(),
                    role: FolderRole::Primary,
                    kind: GalleryFolderKind::ICloudDrive,
                    path: icloud_docs,
                    access_override: None,
                },
                GalleryFolderRoot {
                    id: FolderId::fallback(),
                    role: FolderRole::Fallback,
                    kind: local_kind,
                    path: local_docs,
                    access_override: None,
                },
            ];
        }
        let mut folders = vec![GalleryFolderRoot {
            id: FolderId::primary(),
            role: FolderRole::Primary,
            kind: local_kind,
            path: local_docs,
            access_override: None,
        }];
        if cfg!(target_os = "macos") && folders[0].path != roots.fallback_gallery() {
            folders.push(GalleryFolderRoot {
                id: FolderId::fallback(),
                role: FolderRole::Fallback,
                kind: GalleryFolderKind::OnDevice,
                path: roots.fallback_gallery(),
                access_override: None,
            });
        }
        folders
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

        fn system_status(&self) -> Option<layer_ui_owner::SystemStatus> {
            let battery = ctk_apple::internal_battery().and_then(|power| layer_ui::Battery::from_readings(&[layer_ui::BatteryReading {
                fraction: power.fraction,
                full_wh: None,
                charge: if power.charged {
                    layer_ui::BatteryCharge::Full
                } else if power.charging {
                    layer_ui::BatteryCharge::Charging
                } else {
                    layer_ui::BatteryCharge::Discharging
                },
                low: power.low,
            }]));
            Some(layer_ui_owner::SystemStatus { clock_text: Some(ctk_apple::local_time_text()), battery })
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

        fn device_fonts(&self) -> Option<layer_ui_owner::DeviceFonts> {
            Some(layer_ui_owner::DeviceFonts)
        }

        fn packaged_files(&self) -> Option<layer_ui_owner::PackagedFiles> {
            let root = ctk_apple::bundle_resource_dir()?.join("packaged");
            Some(layer_ui_owner::PackagedFiles::from_directory(root))
        }

        fn gallery_backend(
            &self,
            roots: Option<&StorageRoots>,
        ) -> Option<Arc<dyn layer_ui_owner::GalleryBackend>> {
            let roots = roots?;
            let folders = apple_gallery_roots(roots);
            let cache = layer_ui_owner::ThumbnailCache::new(roots.thumbnails());
            let backend = layer_ui_owner::NativeGalleryBackend::new(folders, cache)
                .with_trash_root(roots.gallery_trash())
                .with_added_resolver(Arc::new(|token| {
                    let (path, guard, refreshed_token) = ctk_apple::resolve_folder_bookmark(token)
                        .map_err(GalleryBackendError::Unreachable)?;
                    Ok(layer_host::gallery::ResolvedAddedFolder {
                        path,
                        guard,
                        refreshed_token,
                    })
                }))
                .with_cloud_probe(Arc::new(apple_cloud_state))
                .with_download_starter(Arc::new(apple_start_download));
            Some(Arc::new(backend))
        }

        fn watch_gallery(
            &self,
            roots: &[PathBuf],
            wake: Arc<dyn Fn() + Send + Sync>,
        ) -> Option<Box<dyn Send + Sync>> {
            ctk_apple::watch_gallery_dirs(roots, wake)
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
        ctk_apple::install_menu_bar(Arc::new(crate::menu_bar::ApplicationMenuBar::new(Arc::clone(&app.shared), app.menu_actions())));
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
        #[cfg(feature = "bench")]
        if let Some(plan) = std::env::var_os("CAPY_BENCH_PLAN").filter(|plan| !plan.is_empty())
            && let Some(documents) = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Documents"))
        {
            use layer_ui_owner::bench::{BenchHost, BenchLaunch, PlanFile, RATE_HZ, ReplayThread, ResultsDir};
            let replay = ReplayThread {
                raise: || ctk_apple::raise_input_thread(Duration::from_nanos(1_000_000_000 / RATE_HZ)),
                wait: "mach_wait_until",
                wait_until: |_, deadline_ns| ctk_apple::wait_until_uptime_ns(deadline_ns),
            };
            let results = ResultsDir::Under(documents.join("capy-bench"));
            let launch = BenchLaunch { plan: PlanFile::Exact(documents.join(plan)), results, close_when_done: cfg!(target_os = "macos"), replay };
            layer_ui_owner::bench::start(&app, launch, BenchHost { platform: if cfg!(target_os = "ios") { "ios" } else { "macos" }, app_id: APP_ID.into(), thermal: thermal_reading });
        }
        let opens = layer_ui_owner::ForwardedOpens::default();
        let forward = opens.clone();
        ctk_apple::on_opened_files(move |paths| forward.open(paths));
        app.run_until_closed(Some(&opens));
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
        assert!(values(ios, "UIFileSharingEnabled").contains("<true/>"));
        assert!(values(ios, "LSSupportsOpeningDocumentsInPlace").contains("<true/>"));
        for plist in [ios, include_str!("../macOS/Info.plist")] {
            assert!(plist.contains("<string>art.capycanvas.project</string>") && plist.contains("<key>CFBundleDocumentTypes</key>"));
            assert_eq!(plist.matches("<key>UTImportedTypeDeclarations</key>").count(), 1);
            assert!(plist.contains("<string>com.adobe.photoshop-image</string>"));
            assert!(plist.contains("<string>com.adobe.photoshop-large-document</string>"));
            assert!(plist.contains("<string>jp.co.celsys.clipstudio-paint</string>"));
            assert!(plist.contains("<string>com.adobe.photoshop-brush</string>"));
            assert!(plist.contains("<string>jp.co.celsys.clipstudio-subtool</string>"));
            assert!(plist.contains("<string>psb</string>"));
            assert!(plist.contains("<string>clip</string>"));
            assert!(plist.contains("<string>si.savage.procreate.document</string>"));
            assert!(plist.contains("<string>procreate</string>"));
            assert!(values(plist, "CFBundleLocalizations").contains("<string>ja</string>"));
        }
    }
}
