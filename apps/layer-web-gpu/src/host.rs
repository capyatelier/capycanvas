use crate::canvas::{WebCanvasParent, install_raster_workers, platform};
use ctk_loop::LoopHost;
use ctk_runtime::router::InputDevice;
use ctk_web::{FrameLoopHost, KeyboardPlatform, WebEmbedded, WebPlatform};
use layer_ui::PenDeviceInfo;
use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices, HostStore, OwnerMsg, SettingsStore};
use std::sync::Arc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

const APP_ID: &str = "art.capycanvas.web";
const ROOT_ID: &str = "capy";

struct WebHostServices {
    workspaces: JsValue,
    platform: layer_ui::Platform,
}

impl WebHostServices {
    fn client_method(&self, name: &str) -> Option<js_sys::Function> {
        js_sys::Reflect::get(&self.workspaces, &name.into()).ok()?.dyn_into().ok()
    }
}

impl HostServices for WebHostServices {
    fn platform(&self) -> layer_ui::Platform {
        self.platform
    }

    fn canvas_platform(&self) -> layer_canvas_host::platform::CanvasPlatform {
        platform()
    }

    fn workspace_store(&self) -> Option<HostStore> {
        self.client_method("execute").map(HostStore::new)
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

    fn remember_theme(&self, theme: layer_ui::Theme) {
        let storage = web_sys::window().and_then(|window| window.local_storage().ok().flatten());
        if let Some(storage) = storage {
            let _ = storage.set_item(layer_ui::THEME_HINT_KEY, theme.hint());
        }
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

#[wasm_bindgen]
pub async fn start(glue: String, workspaces: JsValue) -> Result<(), JsValue> {
    ctk_web::report_panics();
    ctk_web::set_glue_url(&glue);
    layer_host::browser_memory::seed_process_budget();
    let ui_platform = match ctk_web::browser_keyboard_platform() {
        KeyboardPlatform::Apple => layer_ui::Platform::WebApple,
        KeyboardPlatform::Other => layer_ui::Platform::Web,
    };
    let services = WebHostServices { workspaces, platform: ui_platform };
    if let Some(initialize) = services.client_method("initialize") {
        initialize.call1(&services.workspaces, &wasm_bindgen::module())?;
    }
    let localizer = layer_ui::Localizer::shared(layer_ui::UiLanguage::English);
    let instance = layer_host::gpu::process_instance((platform().instance_descriptor)());
    let gpu = layer_host::gpu::process_gpu_headless(&instance, &localizer, wgpu::PowerPreference::HighPerformance).await?;
    install_raster_workers(&gpu.factory, FrameLoopHost.worker_lane("capy-raster-encode")?, FrameLoopHost.worker_lane("capy-raster-decode")?);
    let app = GpuApp::launch_with_platform(APP_ID, window_size(), Arc::new(services), Box::new(WebPlatform::new(ROOT_ID)), |embedded: WebEmbedded| {
        let canvas = embedded.content_canvas().ok_or("The web shell has no canvas layer")?;
        Ok(CanvasHostInit {
            parent: Arc::new(WebCanvasParent::new(canvas)),
            surface_lease: Arc::new(()),
            screen: None,
            pen_info_fn: Arc::new(pen_device_info),
        })
    })?;
    let owner = app.owner.clone();
    ctk_web::on_launch_files(move |files| owner.send(OwnerMsg::OpenFiles(files)));
    while app.ui_presents() == 0 {
        if let Some(failure) = app.startup_failure() {
            return Err(JsValue::from_str(&failure));
        }
        next_task().await?;
    }
    std::mem::forget(app);
    wasm_bindgen_futures::JsFuture::from(ctk_web::first_presented()).await?;
    Ok(())
}

async fn next_task() -> Result<(), JsValue> {
    let window = web_sys::window().ok_or("The page has no window")?;
    let timer = js_sys::Promise::new(&mut |resolve, _| {
        let _ = window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 4);
    });
    wasm_bindgen_futures::JsFuture::from(timer).await.map(drop)
}
