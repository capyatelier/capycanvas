use crate::canvas::{WebCanvasParent, install_raster_workers, platform};
use ctk_loop::LoopHost;
use ctk_runtime::router::InputDevice;
use ctk_web::{FrameLoopHost, KeyboardPlatform, WebEmbedded, WebPlatform};
use layer_ui::PenDeviceInfo;
use layer_ui_owner::{
    CanvasHostInit, GalleryWatchGuard, GalleryWatchWake, GpuApp, HostServices, HostStore, OwnerMsg,
    SettingsStore,
};
use js_sys::Reflect;
use layer_ui::{Battery, BatteryCharge, BatteryReading};
use std::cell::RefCell;
use std::sync::Arc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

pub(crate) const APP_ID: &str = "art.capycanvas.web";
const ROOT_ID: &str = "capy";

struct WebHostServices {
    workspaces: JsValue,
    packaged_files: Option<layer_ui_owner::PackagedFiles>,
    platform: layer_ui::Platform,
}

struct WebGalleryBroadcast {
    channel: JsValue,
    _on_message: Closure<dyn FnMut(JsValue)>,
}

impl Drop for WebGalleryBroadcast {
    fn drop(&mut self) {
        let _ = js_sys::Reflect::set(&self.channel, &"onmessage".into(), &JsValue::NULL);
        if let Ok(close) = js_sys::Reflect::get(&self.channel, &"close".into())
            .and_then(|v| v.dyn_into::<js_sys::Function>())
        {
            let _ = close.call0(&self.channel);
        }
    }
}

impl WebHostServices {
    fn client_method(&self, name: &str) -> Option<js_sys::Function> {
        js_sys::Reflect::get(&self.workspaces, &name.into()).ok()?.dyn_into().ok()
    }
}

thread_local! {
    static BATTERY: RefCell<Option<JsValue>> = const { RefCell::new(None) };
}

fn watch_battery() {
    let navigator = Reflect::get(&js_sys::global(), &"navigator".into()).unwrap_or(JsValue::UNDEFINED);
    let promise = Reflect::get(&navigator, &"getBattery".into())
        .and_then(|get| get.dyn_into::<js_sys::Function>())
        .and_then(|get| get.call0(&navigator))
        .and_then(|promise| promise.dyn_into::<js_sys::Promise>());
    let Ok(promise) = promise else { return };
    wasm_bindgen_futures::spawn_local(async move {
        if let Ok(manager) = wasm_bindgen_futures::JsFuture::from(promise).await {
            BATTERY.with(|battery| *battery.borrow_mut() = Some(manager));
        }
    });
}

fn battery_reading(manager: &JsValue) -> Option<Battery> {
    let value = |key: &str| Reflect::get(manager, &key.into()).ok();
    let number = |key: &str| value(key)?.as_f64();
    let (level, charging) = (number("level")?, value("charging")?.as_bool()?);
    let reports_no_battery = charging && level >= 1.0
        && number("chargingTime") == Some(0.0) && number("dischargingTime") == Some(f64::INFINITY);
    if reports_no_battery {
        return None;
    }
    Battery::from_readings(&[BatteryReading {
        fraction: level,
        full_wh: None,
        charge: if charging { BatteryCharge::Charging } else { BatteryCharge::Discharging },
        low: false,
    }])
}

fn browser_clock() -> Option<String> {
    let options = js_sys::Object::new();
    Reflect::set(&options, &"hour".into(), &"numeric".into()).ok()?;
    Reflect::set(&options, &"minute".into(), &"2-digit".into()).ok()?;
    js_sys::Intl::DateTimeFormat::new(&js_sys::Array::new(), &options).format().call1(&JsValue::UNDEFINED, &js_sys::Date::new_0()).ok()?.as_string()
}

impl HostServices for WebHostServices {
    fn platform(&self) -> layer_ui::Platform {
        self.platform
    }

    fn system_status(&self) -> Option<layer_ui_owner::SystemStatus> {
        let battery = BATTERY.with(|battery| battery.borrow().as_ref().and_then(battery_reading));
        Some(layer_ui_owner::SystemStatus { clock_text: browser_clock(), battery })
    }

    fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform {
        platform()
    }

    fn workspace_store(&self) -> Option<HostStore> {
        self.client_method("execute").zip(self.client_method("observeOwner")).map(|(execute, observe)| HostStore::new(execute, observe))
    }

    fn workspace_import_payload(&self, file: &ctk_runtime::services::FileHandle) -> layer_workspace::ImportPayload {
        ctk_web::web_file(file)
            .map(layer_workspace::ImportPayload::JsFile)
            .unwrap_or(layer_workspace::ImportPayload::Detached)
    }

    fn workspace_owner(&self) -> layer_workspace::Owner {
        let owner = layer_workspace::browser_owner();
        if let Some(hold) = self.client_method("holdOwner") {
            let _ = hold.call1(&self.workspaces, &owner.id.as_str().into());
        }
        owner
    }

    fn settings_store(&self) -> Result<Option<SettingsStore>, String> {
        Ok(Some(SettingsStore::browser()))
    }

    fn paper_store(&self) -> Result<Option<layer_host::PaperStore>, String> {
        Ok(Some(layer_host::PaperStore::browser()))
    }

    fn font_store(&self) -> Result<Option<layer_host::FontStore>, String> {
        Ok(Some(layer_host::FontStore::browser()))
    }

    fn device_fonts(&self) -> Option<layer_ui_owner::DeviceFonts> {
        Some(layer_ui_owner::DeviceFonts)
    }

    fn packaged_files(&self) -> Option<layer_ui_owner::PackagedFiles> {
        self.packaged_files.clone()
    }

    fn remember_theme(&self, theme: layer_ui::Theme) {
        let storage = web_sys::window().and_then(|window| window.local_storage().ok().flatten());
        if let Some(storage) = storage {
            let _ = storage.set_item(layer_ui::THEME_HINT_KEY, theme.hint());
        }
    }

    fn gallery_file_handle(&self) -> layer_ui_owner::GalleryFileHandle {
        |file| file.blob.take().map(ctk_web::blob_file)
    }

    fn gallery_backend(
        &self,
        _roots: Option<&layer_host::StorageRoots>,
    ) -> Option<Arc<dyn layer_ui_owner::GalleryBackend>> {
        let mut backend = layer_host::gallery::OpfsGalleryBackend::new();
        if let Ok(lane) = FrameLoopHost.worker_lane("capy-gallery-hash") {
            backend = backend.with_file_hasher(std::rc::Rc::new(move |file, limit| {
                let lane = lane.clone();
                Box::pin(async move {
                    let handle = ctk_web::blob_file(file);
                    layer_ui_owner::observe_file_in_worker(&lane, &handle, limit).await
                })
            }));
        }
        #[expect(clippy::arc_with_non_send_sync, reason = "GalleryBackend trait requires Arc across hosts while OPFS backend is single-threaded on Wasm")]
        Some(Arc::new(backend))
    }

    fn watch_gallery(
        &self,
        _roots: &[std::path::PathBuf],
        wake: GalleryWatchWake,
    ) -> Option<GalleryWatchGuard> {
        let ctor: js_sys::Function = js_sys::Reflect::get(&js_sys::global(), &"BroadcastChannel".into())
            .ok()?
            .dyn_into()
            .ok()?;
        let channel = js_sys::Reflect::construct(
            &ctor,
            &js_sys::Array::of1(&JsValue::from_str("capy-gallery")),
        )
        .ok()?;
        let on_message = Closure::<dyn FnMut(JsValue)>::new(move |_event: JsValue| {
            wake();
        });
        js_sys::Reflect::set(
            &channel,
            &"onmessage".into(),
            on_message.as_ref().unchecked_ref(),
        )
        .ok()?;
        Some(Box::new(WebGalleryBroadcast {
            channel,
            _on_message: on_message,
        }))
    }
}

fn pen_device_info(device: &InputDevice) -> Arc<PenDeviceInfo> {
    Arc::new(PenDeviceInfo { id: device.id, key: "web:pen".into(), label: "Pen".into(), native_to_surface: layer_core::TiltAxes::default() })
}

fn window_size() -> [u32; 2] {
    web_sys::window().map_or([1280, 800], |window| {
        let dimension = |value: Result<JsValue, JsValue>| value.ok().and_then(|value| value.as_f64()).unwrap_or(800.0) as u32;
        [dimension(window.inner_width()), dimension(window.inner_height())]
    })
}

#[wasm_bindgen(start)]
fn seed_memory_budget() {
    layer_host::browser_memory::seed_process_budget();
}

#[wasm_bindgen]
pub async fn start(glue: String, workspaces: JsValue, packaged_files: JsValue) -> Result<(), JsValue> {
    ctk_web::report_panics();
    ctk_web::set_glue_url(&glue);
    if let Some(transport) = layer_host::browser_store_transport() {
        ctk_web::configure_dir_handle_transport(transport);
    }
    let ui_platform = match ctk_web::browser_keyboard_platform() {
        KeyboardPlatform::Apple => layer_ui::Platform::WebApple,
        KeyboardPlatform::Other => layer_ui::Platform::Web,
    };
    let services = WebHostServices {
        workspaces,
        packaged_files: layer_ui_owner::PackagedFiles::browser(packaged_files),
        platform: ui_platform,
    };
    watch_battery();
    if let Some(initialize) = services.client_method("initialize") {
        initialize.call1(&services.workspaces, &wasm_bindgen::module())?;
    }
    let localizer = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let instance = layer_host::gpu::process_instance((platform().instance_descriptor)());
    let gpu = layer_host::gpu::process_gpu_headless(&instance, &localizer, wgpu::PowerPreference::HighPerformance).await?;
    install_raster_workers(&gpu.factory, ctk_web::transfer_worker_lane("capy-raster-encode")?, FrameLoopHost.worker_lane("capy-raster-decode")?);
    let app = GpuApp::launch_with_platform(APP_ID, window_size(), Arc::new(services), Box::new(WebPlatform::new(ROOT_ID)), |embedded: WebEmbedded| {
        let canvas = embedded.content_canvas().ok_or("The web shell has no canvas layer")?;
        Ok(CanvasHostInit {
            parent: Arc::new(WebCanvasParent::new(canvas)),
            surface_lease: Arc::new(()),
            screen: None,
            pen_info_fn: Arc::new(pen_device_info),
        })
    })?;
    #[cfg(feature = "bench")]
    let bench_owner = app.owner.clone();
    let owner = app.owner.clone();
    ctk_web::on_launch_files(move |files| owner.send(OwnerMsg::OpenFiles(files)));
    let mut unreadable = 0;
    while app.ui_presents() <= unreadable || app.awaits_font() {
        if app.awaits_font() { unreadable = app.ui_presents(); }
        if let Some(failure) = app.startup_failure() {
            return Err(JsValue::from_str(&failure));
        }
        next_task().await?;
    }
    std::mem::forget(app);
    wasm_bindgen_futures::JsFuture::from(ctk_web::first_presented()).await?;
    #[cfg(feature = "bench")]
    crate::bench::install(bench_owner)?;
    Ok(())
}

async fn next_task() -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("The page has no window")?;
    let timer = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 4);
    });
    wasm_bindgen_futures::JsFuture::from(timer).await.map(drop)
}
