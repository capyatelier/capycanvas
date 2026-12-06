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
        OpenFileHandler, SingleInstance, Win32EmbeddedSurface, Win32RuntimePlatform, claim_or_forward, thread_cpu_ms,
    };
    use layer_ui::{Platform, ScreenInfo};
    use layer_ui_owner::{
        CanvasHostInit, GpuApp, HostServices, LaunchProbeInfo, win32_pen_device_info,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    pub const APP_ID: &str = "art.capycanvas.gpu.win";
    pub const DEFAULT_INITIAL_SIZE: [u32; 2] = [1440, 960];

    struct Win32HostServices {
        window_id: Arc<AtomicU64>,
        latency_trace: bool,
    }

    impl HostServices for Win32HostServices {
        fn init_process(&self) {
            if let Ok(roots) = storage::roots() {
                let _ = roots.clear_temp();
            }
        }

        fn platform(&self) -> Platform {
            Platform::Windows
        }

        fn system_status(&self) -> Option<(layer_ui_owner::SystemStatus, Duration)> {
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
            let until_minute = 60_000 - u64::from(now.wSecond) * 1000 - u64::from(now.wMilliseconds);
            Some((layer_ui_owner::SystemStatus { clock_text, battery }, Duration::from_millis(until_minute.max(1))))
        }

        fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform {
            layer_windows_common::canvas::platform(ctk_win32::qpc_now_ns, thread_cpu_ms)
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

        fn on_latency_trace(&self, trace: &layer_canvas_host::latency_trace::LatencyTrace) {
            let window_id = self.window_id.load(Ordering::Acquire);
            let prefix = storage::latency_trace_prefix(std::process::id(), window_id);
            if let Ok(cwd) = std::env::current_dir()
                && let Err(err) = trace.dump(&cwd, &prefix)
            {
                eprintln!("layer-windows-gpu latency trace write error: {err}");
            }
        }

        fn photo_decoder(&self) -> Option<layer_host::photo_reader::Decoder> {
            Some(photo_reader::read)
        }

        fn downloads_dir(&self) -> Option<PathBuf> {
            use windows::Win32::UI::Shell::{FOLDERID_Downloads, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
            let path = unsafe { SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) }.ok()?;
            let text = unsafe { path.to_string() }.ok();
            unsafe { windows::Win32::System::Com::CoTaskMemFree(Some(path.0 as _)) };
            text.map(PathBuf::from)
        }
    }

    pub fn launch_app_with_options(
        app_id: &str,
        initial_size: [u32; 2],
        instance: SingleInstance,
        on_open_file: OpenFileHandler,
    ) -> Result<GpuApp, String> {
        let window_id = Arc::new(AtomicU64::new(0));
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
                let screen = embedded.screen_extent.map(|extent| ScreenInfo {
                    extent,
                    ppi: embedded.screen_ppi.map(|ppi| ppi.round().max(1.0) as u32),
                });
                Ok(CanvasHostInit {
                    parent: Arc::new(parent),
                    surface_lease: embedded.surface_lease,
                    screen,
                    pen_info_fn: Arc::new(win32_pen_device_info),
                })
            },
        )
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
        let Some(_claim) = claim_or_forward(&instance, &cli_paths)? else { return Ok(()) };

        let (open_tx, open_rx) = mpsc::channel::<Vec<PathBuf>>();
        let open_handler = Arc::new(move |paths| {
            let _ = open_tx.send(paths);
        });
        let app = launch_app_with_options(APP_ID, launch.window_size.unwrap_or(DEFAULT_INITIAL_SIZE), instance, open_handler)?;
        let _ = app.wait_configured(Duration::from_secs(10));
        app.open_files(cli_paths);

        while app.is_open() {
            match open_rx.recv_timeout(Duration::from_millis(25)) {
                Ok(paths) => app.open_files(paths),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }

        app.close();
        Ok(())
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
