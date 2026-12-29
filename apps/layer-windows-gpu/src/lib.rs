pub mod storage;

#[cfg(target_os = "windows")]
pub mod canvas;
#[cfg(target_os = "windows")]
pub mod display;
#[cfg(target_os = "windows")]
mod host {
    use crate::canvas::Win32CanvasParent;
    use layer_windows_common::photo_reader;
    use crate::storage;
    use ctk_win32::{
        OpenFileHandler, SingleInstance, Win32EmbeddedSurface, Win32RuntimePlatform, claim_or_forward,
    };
    use layer_ui::Platform;
    use layer_ui_owner::{
        CanvasHostInit, GpuApp, HostServices, LaunchProbeInfo, screen_info, win32_pen_device_info,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    pub const APP_ID: &str = "art.capycanvas.gpu.win";
    pub const DEFAULT_INITIAL_SIZE: [u32; 2] = [1440, 960];
    pub const STARTUP_FAILURE_EXIT: i32 = 3;

    struct Win32HostServices {
        window_id: Arc<AtomicU64>,
        latency_trace: bool,
    }

    impl HostServices for Win32HostServices {
        fn init_process(&self) {
            if let Ok(roots) = storage::roots() {
                let _ = roots.clear_temp();
                layer_core::run_log::start(roots.run_log(), &layer_ui::build_version());
            }
        }

        fn crash_facts(&self) -> Option<fn() -> layer_host::crash_report::System> {
            Some(layer_windows_common::crash_facts::read)
        }

        fn platform(&self) -> Platform {
            Platform::Windows
        }

        fn system_status(&self) -> Option<layer_ui_owner::SystemStatus> {
            use windows::{
                Win32::Globalization::{GetTimeFormatEx, TIME_NOSECONDS},
                Win32::System::{Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS}, SystemInformation::GetLocalTime},
                core::PCWSTR,
            };
            let now = unsafe { GetLocalTime() };
            let mut text = [0u16; 128];
            let n = unsafe { GetTimeFormatEx(PCWSTR::null(), TIME_NOSECONDS, Some(&now), PCWSTR::null(), Some(&mut text)) };
            let clock_text = (n > 1).then(|| String::from_utf16_lossy(&text[..n as usize - 1]));
            let mut power = SYSTEM_POWER_STATUS::default();
            let battery = (unsafe { GetSystemPowerStatus(&mut power) }.is_ok()
                && power.BatteryFlag & 128 == 0 && power.BatteryLifePercent <= 100).then(|| {
                    let charge = if power.BatteryFlag & 8 != 0 {
                        layer_ui::BatteryCharge::Charging
                    } else if power.BatteryLifePercent == 100 && power.ACLineStatus == 1 {
                        layer_ui::BatteryCharge::Full
                    } else if power.ACLineStatus == 0 {
                        layer_ui::BatteryCharge::Discharging
                    } else if power.ACLineStatus == 1 {
                        layer_ui::BatteryCharge::Idle
                    } else {
                        layer_ui::BatteryCharge::Unknown
                    };
                    layer_ui::Battery::from_readings(&[layer_ui::BatteryReading {
                        fraction: f64::from(power.BatteryLifePercent) / 100.,
                        full_wh: None,
                        charge,
                        low: power.BatteryFlag & (2 | 4) != 0,
                    }])
                }).flatten();
            Some(layer_ui_owner::SystemStatus { clock_text, battery })
        }

        fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform {
            layer_windows_common::canvas::platform(ctk_win32::qpc_now_ns)
        }

        fn workspace_store(&self) -> Option<layer_ui_owner::HostStore> {
            storage::roots().ok().and_then(|roots| layer_ui_owner::HostStore::shared(&roots.workspaces()).ok())
        }

        fn storage_roots(&self) -> Result<Option<layer_host::StorageRoots>, String> {
            storage::roots().map(|roots| Some(roots.clone()))
        }

        fn settings_store(&self) -> Result<Option<layer_ui_owner::SettingsStore>, String> {
            storage::roots().map(|roots| Some(layer_ui_owner::SettingsStore::file(roots.settings())))
        }

        fn device_fonts(&self) -> Option<layer_ui_owner::DeviceFonts> {
            Some(layer_ui_owner::DeviceFonts)
        }

        fn packaged_files(&self) -> Option<layer_ui_owner::PackagedFiles> {
            let exe = std::env::current_exe().ok()?;
            let root = exe.parent()?.join("packaged");
            Some(layer_ui_owner::PackagedFiles::from_directory(root))
        }

        fn wants_launch_probe(&self) -> bool {
            self.latency_trace
        }

        fn on_launch_probe(&self, probe: LaunchProbeInfo) {
            let window_id = self.window_id.load(Ordering::Acquire);
            if let Ok(cwd) = std::env::current_dir()
                && let Err(err) = storage::write_probe_file(&cwd, &probe, window_id)
            {
                eprintln!("layer-windows-gpu probe write error: {err}");
            }
        }

        fn on_latency_trace(&self, trace: &layer_canvas_host::frame_record::FrameRecorder) {
            let window_id = self.window_id.load(Ordering::Acquire);
            let prefix = storage::latency_trace_prefix(std::process::id(), window_id);
            if let Ok(cwd) = std::env::current_dir()
                && let Err(err) = trace.dump(&cwd, &prefix)
            {
                eprintln!("layer-windows-gpu latency trace write error: {err}");
            }
        }

        fn photo_decoder(&self) -> layer_host::photo_reader::Decoder {
            photo_reader::read
        }

        fn photo_layers_decoder(&self) -> layer_host::photo_reader::LayeredDecoder {
            photo_reader::read_layers
        }

        fn photo_preview_decoder(&self) -> layer_host::photo_reader::PreviewDecoder {
            photo_reader::preview
        }

        fn downloads_dir(&self) -> Option<PathBuf> {
            layer_windows_common::storage::downloads()
        }

        fn gallery_backend(
            &self,
            roots: Option<&layer_host::StorageRoots>,
        ) -> Option<Arc<dyn layer_ui_owner::GalleryBackend>> {
            let roots = roots?;
            let folders = storage::storage()
                .ok()
                .filter(|stored| stored.roots() == roots)
                .map(layer_windows_common::storage::Storage::gallery_roots)
                .unwrap_or_else(|| layer_windows_common::storage::gallery_roots(roots));
            let cache = layer_ui_owner::ThumbnailCache::new(roots.thumbnails());
            let backend = layer_ui_owner::NativeGalleryBackend::new(folders, cache)
                .with_trash_root(roots.gallery_trash())
                .with_cloud_probe(Arc::new(layer_windows_common::storage::probe_cloud_state))
                .with_download_starter(Arc::new(layer_windows_common::storage::start_cloud_download));
            Some(Arc::new(backend))
        }

        fn watch_gallery(
            &self,
            roots: &[PathBuf],
            wake: Arc<dyn Fn() + Send + Sync>,
        ) -> Option<Box<dyn Send + Sync>> {
            layer_windows_common::gallery_watch::watch(roots, wake)
        }
    }

    pub fn launch_app_with_options(
        app_id: &str,
        initial_size: [u32; 2],
        instance: SingleInstance,
        on_open_file: OpenFileHandler,
        window_id: Arc<AtomicU64>,
    ) -> Result<GpuApp, String> {
        let services = Arc::new(Win32HostServices {
            window_id: Arc::clone(&window_id),
            latency_trace: storage::latency_trace_enabled(),
        });
        let platform = Win32RuntimePlatform::new()
            .with_single_instance(instance)
            .with_open_file_handler(on_open_file);
        GpuApp::launch_with_platform(
            app_id,
            initial_size,
            services,
            Box::new(platform),
            move |embedded: Win32EmbeddedSurface| {
                window_id.store(embedded.hwnd as u64, Ordering::Release);
                let parent = Win32CanvasParent::from_embedded(&embedded)?;
                Ok(CanvasHostInit {
                    parent: Arc::new(parent),
                    surface_lease: embedded.surface_lease,
                    screen: embedded.screen.map(screen_info),
                    pen_info_fn: Arc::new(win32_pen_device_info),
                })
            },
        )
    }

    fn show_startup_failure(window: u64, message: &str) {
        use windows::Win32::{Foundation::HWND, UI::WindowsAndMessaging::{GetWindowTextW, MB_ICONERROR, MB_OK, MessageBoxW}};
        use windows::core::HSTRING;
        let owner = HWND(window as _);
        let mut title = [0u16; 256];
        let length = if window == 0 { 0 } else { unsafe { GetWindowTextW(owner, &mut title) }.max(0) as usize };
        let caption = HSTRING::from_wide(&title[..length]);
        unsafe { MessageBoxW((window != 0).then_some(owner), &HSTRING::from(message), &caption, MB_OK | MB_ICONERROR) };
    }

    pub fn run() -> Result<(), String> {
        let Some(launch) = layer_ui_owner::launch_args(std::env::args().skip(1)) else { std::process::exit(1) };
        let cli_paths = launch.files;
        let storage = storage::storage()?;
        let name = storage.instance_name();
        let instance = SingleInstance {
            window_class: storage::instance_window_class(&String::from_utf16_lossy(&name[..name.len() - 1])),
            open_paths_tag: storage::OPEN_PATHS_TAG,
        };
        let Some(_claim) = claim_or_forward(&instance, &cli_paths)? else {
            #[cfg(feature = "bench")]
            if let Some(bench) = &launch.bench {
                layer_ui_owner::bench::refuse_forwarded(bench, &bench_host());
            }
            return Ok(());
        };

        let opens = layer_ui_owner::ForwardedOpens::default();
        let forward = opens.clone();
        let open_handler = Arc::new(move |paths| forward.open(paths));
        let window_id = Arc::new(AtomicU64::new(0));
        let app = launch_app_with_options(APP_ID, launch.window_size.unwrap_or(DEFAULT_INITIAL_SIZE), instance, open_handler, Arc::clone(&window_id))?;
        if app.wait_configured(Duration::from_secs(10)).is_err()
            && let Some(failure) = app.startup_failure()
        {
            show_startup_failure(window_id.load(Ordering::Acquire), &failure);
            std::process::exit(STARTUP_FAILURE_EXIT);
        }
        #[cfg(feature = "bench")]
        let (cli_paths, bench) = match launch.bench {
            Some(bench) => (Vec::new(), Some(layer_ui_owner::bench::start(&app, layer_ui_owner::bench::BenchLaunch::desktop(bench, ctk_win32::raise_input_thread), bench_host()))),
            None => (cli_paths, None),
        };
        app.open_files(cli_paths);
        app.run_until_closed(Some(&opens));
        if let Some(log) = layer_core::run_log::running() { log.flush(); }
        #[cfg(feature = "bench")]
        if let Some(bench) = bench {
            std::process::exit(bench.exit_code());
        }
        Ok(())
    }

    #[cfg(feature = "bench")]
    fn bench_host() -> layer_ui_owner::bench::BenchHost {
        layer_ui_owner::bench::BenchHost { platform: "windows", app_id: storage::DEFAULT_FOLDER.into(), thermal: || layer_ui_owner::bench::Thermal::UNKNOWN }
    }
}

#[cfg(target_os = "windows")]
pub use host::{APP_ID, DEFAULT_INITIAL_SIZE, launch_app_with_options, run};

#[cfg(test)]
mod tests {
    #[test]
    fn w22_the_app_manifest_keeps_the_shipped_dpi_long_path_and_windows_10_settings() {
        let manifest = include_str!("../app.manifest");
        for setting in [">PerMonitorV2</dpiAwareness>", ">true</longPathAware>", "<supportedOS Id=\"{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}\" />"] {
            assert!(manifest.contains(setting), "{setting}");
        }
    }
}
