use crate::canvas::{AndroidCanvasParent, platform};
use ctk_android::{AndroidEmbeddedSurface, AndroidRuntimePlatform};
use ctk_runtime::router::PenDeviceDescriptor;
use jni::JNIEnv;
use jni::objects::{JClass, JString};
use layer_canvas_host::platform::CanvasPlatform;
use layer_host::StorageRoots;
use layer_ui::{DocumentLocation, PenDeviceInfo};
use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const APP_ID: &str = "art.capycanvas.gpu";
const INITIAL_LOGICAL_SIZE: [u32; 2] = [1280, 800];

static RUNNING: AtomicBool = AtomicBool::new(false);

struct AndroidHostServices {
    roots: StorageRoots,
}

impl HostServices for AndroidHostServices {
    fn choose_files(&self, _request: &layer_ui_owner::FileChooserRequest) -> Result<layer_ui_owner::FileChoice, String> {
        Ok(layer_ui_owner::FileChoice::Cancelled)
    }

    fn init_process(&self) {
        if let Err(error) = self.roots.clear_temp() {
            eprintln!("{error}");
        }
    }

    fn platform(&self) -> layer_ui::Platform {
        layer_ui::Platform::Android
    }

    fn canvas_platform(&self) -> CanvasPlatform {
        platform()
    }

    fn workspaces_dir(&self) -> Option<PathBuf> {
        Some(self.roots.workspaces())
    }

    fn settings_path(&self) -> Result<Option<PathBuf>, String> {
        Ok(Some(self.roots.settings()))
    }

    fn import_photo(
        &self,
        _path: &Path,
        _policy: layer_ui::PhotoOpenPolicy,
        _localization: &layer_ui::Localizer,
    ) -> Result<(layer_core::Document, Option<DocumentLocation>), String> {
        Err("Opening files is not available yet".into())
    }
}

fn pen_device_info(descriptor: &PenDeviceDescriptor) -> Arc<PenDeviceInfo> {
    Arc::new(PenDeviceInfo {
        id: descriptor.device_id,
        key: "android:pen".into(),
        label: "Pen".into(),
        native_to_surface: layer_core::TiltAxes::default(),
    })
}

fn run(roots: StorageRoots) {
    let launched = GpuApp::launch_with_platform(
        APP_ID,
        INITIAL_LOGICAL_SIZE,
        Arc::new(AndroidHostServices { roots }),
        Box::new(AndroidRuntimePlatform),
        |embedded: AndroidEmbeddedSurface| {
            Ok(CanvasHostInit {
                parent: Arc::new(AndroidCanvasParent { window: embedded.canvas, frame_timeline: embedded.frame_timeline, buffer_quarter_turns: embedded.buffer_quarter_turns }),
                surface_lease: embedded.surface_lease,
                screen: None,
                pen_info_fn: Arc::new(pen_device_info),
            })
        },
    );
    match launched {
        Ok(app) => {
            while app.is_open() {
                std::thread::sleep(Duration::from_millis(100));
            }
            app.close();
        }
        Err(error) => eprintln!("Capy Canvas GPU launch failed: {error}"),
    }
    RUNNING.store(false, Ordering::Release);
}

fn storage_roots(env: &mut JNIEnv, files: &JString, no_backup: &JString, cache: &JString) -> Result<StorageRoots, String> {
    let mut path = |value: &JString| env.get_string(value).map(|text| PathBuf::from(String::from(text))).map_err(|error| error.to_string());
    let (files, no_backup, cache) = (path(files)?, path(no_backup)?, path(cache)?);
    StorageRoots::resolve(|| {
        Ok(StorageRoots { config: files.clone(), data: files, state: no_backup, temp: cache.join("temp"), cache })
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_gpu_GpuActivity_launch<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    files: JString<'local>,
    no_backup: JString<'local>,
    cache: JString<'local>,
) {
    static LOGCAT: std::sync::Once = std::sync::Once::new();
    LOGCAT.call_once(|| crate::logcat::forward_stderr("CapyGpu"));
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    let launched = storage_roots(&mut env, &files, &no_backup, &cache).and_then(|roots| {
        std::thread::Builder::new().name("capy-gpu-app".into()).spawn(move || run(roots)).map(drop).map_err(|error| error.to_string())
    });
    if let Err(cause) = launched {
        RUNNING.store(false, Ordering::Release);
        let _ = env.throw_new("java/lang/IllegalStateException", cause);
    }
}
