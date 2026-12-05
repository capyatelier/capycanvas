pub mod storage;

#[cfg(target_os = "windows")]
pub mod canvas;
#[cfg(target_os = "windows")]
pub mod display;
#[cfg(target_os = "windows")]
mod save_dialog;

#[cfg(target_os = "windows")]
mod host {
    use crate::canvas::Win32CanvasParent;
    use layer_windows_common::photo_reader;
    use crate::storage;
    use ctk_win32::{
        SingleInstance, Win32EmbeddedSurface, Win32RuntimePlatform, thread_cpu_ms,
        try_forward_to_existing_instance,
    };
    use layer_ui::{DocumentLocation, ImportIntent, ImportOutcome, Platform, ScreenInfo};
    use layer_ui_owner::{
        CanvasHostInit, GpuApp, HostServices, LaunchProbeInfo, win32_pen_device_info,
    };
    use std::fs::File;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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

        fn choose_save_file(&self, title: &str, suggested_name: &str) -> Result<Option<PathBuf>, String> {
            let hwnd = self.window_id.load(Ordering::Acquire);
            crate::save_dialog::choose(hwnd, title, suggested_name).map_err(|error| error.to_string())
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

        fn workspaces_dir(&self) -> Option<PathBuf> {
            storage::roots().ok().map(|roots| roots.workspaces())
        }

        fn load_saved_settings(&self) -> Option<String> {
            let roots = storage::roots().ok()?;
            storage::load_saved_settings_from(&roots.settings())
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

        fn import_photo(
            &self,
            path: &Path,
            policy: layer_ui::PhotoOpenPolicy,
            localization: &layer_ui::Localizer,
        ) -> Result<(layer_core::Document, Option<DocumentLocation>), String> {
            let file = File::open(path).map_err(|e| e.to_string())?;
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Photo".into());
            let cancelled = AtomicBool::new(false);
            let outcome = layer_ui::read_import_with_decoder(
                file,
                ImportIntent::Open,
                policy,
                layer_ui::photo_name(&file_name, localization),
                Default::default(),
                layer_ui::photo_decode_limits(),
                &cancelled,
                |mut input, limits, cancelled| photo_reader::read(&mut input, limits, cancelled),
            )?;
            let imported = match outcome {
                ImportOutcome::Editable(imported) => imported,
                ImportOutcome::Package(_) => {
                    return Err("Unsupported preserved package".into());
                }
            };
            let location = imported.source.adoption_location(Some(DocumentLocation {
                uri: path.to_string_lossy().into_owned(),
                name: file_name,
            }));
            Ok((imported.project, location))
        }
    }

    pub fn launch_app_with_options(
        app_id: &str,
        initial_size: [u32; 2],
        instance: SingleInstance,
        on_open_file: Arc<dyn Fn(PathBuf) + Send + Sync>,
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
        let cli_paths = storage::parse_cli_paths(std::env::args().skip(1));
        let storage = storage::storage()?;
        let name = storage.instance_name();
        let instance = SingleInstance {
            window_class: storage::instance_window_class(&String::from_utf16_lossy(&name[..name.len() - 1])),
            open_paths_tag: storage::OPEN_PATHS_TAG,
        };
        let forward_strings: Vec<String> = cli_paths
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect();
        if try_forward_to_existing_instance(&instance, &forward_strings)? {
            return Ok(());
        }

        let (open_tx, open_rx) = mpsc::channel::<PathBuf>();
        let open_handler: Arc<dyn Fn(PathBuf) + Send + Sync> = Arc::new(move |path| {
            let _ = open_tx.send(path);
        });
        let app = launch_app_with_options(APP_ID, DEFAULT_INITIAL_SIZE, instance, open_handler)?;
        let _ = app.wait_configured(Duration::from_secs(10));

        for path in cli_paths {
            if let Err(err) = app.open_photo(path) {
                eprintln!("layer-windows-gpu open error: {err}");
            }
        }

        while app.is_open() {
            match open_rx.recv_timeout(Duration::from_millis(25)) {
                Ok(path) => {
                    if let Err(err) = app.open_photo(path) {
                        eprintln!("layer-windows-gpu open error: {err}");
                    }
                }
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
