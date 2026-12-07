use crate::canvas::{AndroidCanvasParent, platform};
use ctk_android::{AndroidEmbeddedSurface, AndroidRuntimePlatform};
use ctk_runtime::router::InputDevice;
use jni::{JNIEnv, JavaVM};
use jni::objects::{GlobalRef, JClass, JObject, JString};
use layer_canvas_host::platform::CanvasPlatform;
use layer_host::StorageRoots;
use layer_ui::PenDeviceInfo;
use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices};
use std::path::PathBuf;
use std::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const APP_ID: &str = layer_host::StorageIdentity::ANDROID.chosen(cfg!(feature = "release-identity"));
const INITIAL_LOGICAL_SIZE: [u32; 2] = [1280, 800];

static RUNNING: AtomicBool = AtomicBool::new(false);

struct AndroidHostServices {
    roots: StorageRoots,
    earlier_settings: Option<String>,
}

impl HostServices for AndroidHostServices {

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

    fn workspace_store(&self) -> Option<layer_ui_owner::HostStore> {
        layer_ui_owner::HostStore::shared(&self.roots.workspaces()).ok()
    }

    fn storage_roots(&self) -> Result<Option<layer_host::StorageRoots>, String> {
        Ok(Some(self.roots.clone()))
    }

    fn settings_store(&self) -> Result<Option<layer_ui_owner::SettingsStore>, String> {
        Ok(Some(layer_ui_owner::SettingsStore::file_or_earlier(self.roots.settings(), self.earlier_settings.clone())))
    }
}

fn pen_device_info(descriptor: &InputDevice) -> Arc<PenDeviceInfo> {
    Arc::new(PenDeviceInfo {
        id: descriptor.id,
        key: "android:pen".into(),
        label: "Pen".into(),
        native_to_surface: layer_core::TiltAxes::default(),
    })
}

fn saved_preference(vm: &JavaVM, preferences: &GlobalRef, key: &str) -> Option<String> {
    let mut env = vm.attach_current_thread().ok()?;
    let key = env.new_string(key).ok()?;
    let value = env.call_method(preferences, "getString", "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;", &[(&key).into(), (&JObject::null()).into()]);
    let value = JString::from(value.ok()?.l().ok()?);
    if value.is_null() {
        return None;
    }
    env.get_string(&value).ok().map(String::from)
}

fn run(roots: StorageRoots, vm: JavaVM, preferences: GlobalRef) {
    let earlier_settings = saved_preference(&vm, &preferences, "settings");
    let launched = GpuApp::launch_with_platform(
        APP_ID,
        INITIAL_LOGICAL_SIZE,
        Arc::new(AndroidHostServices { roots, earlier_settings }),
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
            if let Err(error) = app.wait_configured(Duration::from_secs(30)) {
                eprintln!("{error}");
            }
            let opens = layer_ui_owner::ForwardedOpens::default();
            let forward = opens.clone();
            ctk_android::forward_opened_files(Some(Box::new(move |files| forward.open(files))));
            app.run_until_closed(Some(&opens));
            ctk_android::forward_opened_files(None);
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
    preferences: JObject<'local>,
) {
    ctk_android::jni_entry((), || {
        static LOGCAT: std::sync::Once = std::sync::Once::new();
        LOGCAT.call_once(|| crate::logcat::forward_stderr("CapyGpu"));
        if RUNNING.swap(true, Ordering::AcqRel) {
            return;
        }
        let launched = storage_roots(&mut env, &files, &no_backup, &cache).and_then(|roots| {
            let vm = env.get_java_vm().map_err(|error| error.to_string())?;
            let preferences = env.new_global_ref(&preferences).map_err(|error| error.to_string())?;
            std::thread::Builder::new().name("capy-gpu-app".into()).spawn(move || run(roots, vm, preferences)).map(drop).map_err(|error| error.to_string())
        });
        if let Err(cause) = launched {
            RUNNING.store(false, Ordering::Release);
            let _ = env.throw_new("java/lang/IllegalStateException", cause);
        }
    })
}
