use crate::canvas::{AndroidCanvasParent, platform};
use ctk_android::{AndroidEmbeddedSurface, AndroidRuntimePlatform};
use ctk_runtime::router::InputDevice;
use jni::{JNIEnv, JavaVM};
use jni::objects::{GlobalRef, JClass, JObject, JString};
use layer_canvas_host::platform::CanvasPlatform;
use layer_host::StorageRoots;
use layer_host::gallery::{
    AndroidGalleryBackend, AndroidGalleryBridge, AndroidRawEntry, AndroidWriteReply,
    GalleryBackendError, android_shared_folder_name,
};
use layer_ui::PenDeviceInfo;
use layer_ui::gallery::GalleryFolderKind;
use layer_ui_owner::{CanvasHostInit, GpuApp, HostServices};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const APP_ID: &str = layer_host::StorageIdentity::ANDROID.chosen(cfg!(feature = "release-identity"), cfg!(feature = "bench"));
const INITIAL_LOGICAL_SIZE: [u32; 2] = [1280, 800];

static RUNNING: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "bench")]
static BENCH_PLAN: std::sync::Mutex<Option<(PathBuf, PathBuf)>> = std::sync::Mutex::new(None);

struct JniAndroidGalleryBridge;

fn parse_bridge_error(reply: &str, name: &str) -> GalleryBackendError {
    if let Some(detail) = reply.strip_prefix("E:ALREADY_EXISTS:") {
        GalleryBackendError::AlreadyExists(detail.to_owned())
    } else if let Some(detail) = reply.strip_prefix("E:NOT_FOUND:") {
        GalleryBackendError::NotFound(detail.to_owned())
    } else if let Some(detail) = reply.strip_prefix("E:UNREACHABLE:") {
        GalleryBackendError::Unreachable(detail.to_owned())
    } else if let Some(detail) = reply.strip_prefix("E:READ_ONLY:") {
        GalleryBackendError::ReadOnly(detail.to_owned())
    } else if let Some(detail) = reply.strip_prefix("E:DISK_FULL:") {
        GalleryBackendError::DiskFull {
            name: name.to_owned(),
            detail: detail.to_owned(),
        }
    } else if let Some(detail) = reply.strip_prefix("E:INVALID:") {
        GalleryBackendError::Invalid(detail.to_owned())
    } else if let Some(detail) = reply.strip_prefix("E:IO:") {
        GalleryBackendError::Io(detail.to_owned())
    } else {
        GalleryBackendError::Io(reply.to_owned())
    }
}

impl AndroidGalleryBridge for JniAndroidGalleryBridge {
    fn has_saf_tree(&self, tree_uri: &str) -> bool {
        ctk_android::gallery_has_saf_tree(tree_uri)
    }

    fn initial_tree_uri(&self, folder_name: &str) -> Option<String> {
        ctk_android::gallery_initial_tree_uri(folder_name)
    }

    fn tree_kind(&self, tree_uri: &str, default_folder: &str) -> GalleryFolderKind {
        let location = ctk_android::gallery_tree_location(tree_uri, default_folder);
        if location.as_ref().is_some_and(Vec::is_empty) {
            return GalleryFolderKind::LocalDocuments;
        }
        let mut labels = location.into_iter().flatten().map(|label| {
            (!label.trim().is_empty()).then_some(label)
        });
        GalleryFolderKind::Chosen { name: labels.next().flatten(), provider: labels.next().flatten() }
    }

    fn list(
        &self,
        folder_name: &str,
        tree_uri: Option<&str>,
    ) -> Result<Vec<AndroidRawEntry>, GalleryBackendError> {
        let rows = ctk_android::gallery_list(folder_name, tree_uri)
            .map_err(GalleryBackendError::Unreachable)?;
        if let Some(first) = rows.first()
            && first.starts_with("E:")
        {
            return Err(parse_bridge_error(first, folder_name));
        }
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let mut parts = row.splitn(5, '\t');
            let Some(kind) = parts.next() else { continue };
            let Some(rel_path) = parts.next() else { continue };
            let size = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let modified_ms = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
            let uri = parts.next().unwrap_or_default().to_owned();
            out.push(AndroidRawEntry {
                rel_path: rel_path.to_owned(),
                directory: kind == "D",
                size,
                modified_ms,
                uri,
            });
        }
        Ok(out)
    }

    fn open_read(&self, uri: &str) -> Result<std::fs::File, GalleryBackendError> {
        ctk_android::gallery_open_read(uri).map_err(|e| GalleryBackendError::Io(e.to_string()))
    }

    fn write_from_file(
        &self,
        folder_name: &str,
        tree_uri: Option<&str>,
        rel_path: &str,
        temp_file: &Path,
        no_replace: bool,
    ) -> Result<AndroidWriteReply, GalleryBackendError> {
        let reply = ctk_android::gallery_write_from_file(
            folder_name,
            tree_uri,
            rel_path,
            &temp_file.to_string_lossy(),
            no_replace,
        )
        .map_err(GalleryBackendError::Io)?;
        let Some(rest) = reply.strip_prefix("OK\t") else {
            return Err(parse_bridge_error(&reply, rel_path));
        };
        let mut parts = rest.splitn(4, '\t');
        let size = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let modified_ms = parts.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let uri = parts.next().unwrap_or_default().to_owned();
        let actual_name = parts
            .next()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        Ok(AndroidWriteReply {
            size,
            modified_ms,
            uri,
            actual_name,
        })
    }

    fn rename(
        &self,
        folder_name: &str,
        tree_uri: Option<&str>,
        from_rel: &str,
        to_rel: &str,
        no_replace: bool,
    ) -> Result<(), GalleryBackendError> {
        let reply = ctk_android::gallery_rename(folder_name, tree_uri, from_rel, to_rel, no_replace)
            .map_err(GalleryBackendError::Io)?;
        if reply == "OK" {
            Ok(())
        } else {
            Err(parse_bridge_error(&reply, to_rel))
        }
    }

    fn remove(
        &self,
        folder_name: &str,
        tree_uri: Option<&str>,
        rel_path: &str,
        recursive: bool,
    ) -> Result<(), GalleryBackendError> {
        let reply = ctk_android::gallery_remove(folder_name, tree_uri, rel_path, recursive)
            .map_err(GalleryBackendError::Io)?;
        if reply == "OK" {
            Ok(())
        } else {
            Err(parse_bridge_error(&reply, rel_path))
        }
    }

    fn mkdir(
        &self,
        folder_name: &str,
        tree_uri: Option<&str>,
        rel_path: &str,
    ) -> Result<(), GalleryBackendError> {
        let reply = ctk_android::gallery_mkdir(folder_name, tree_uri, rel_path)
            .map_err(GalleryBackendError::Io)?;
        if reply == "OK" {
            Ok(())
        } else {
            Err(parse_bridge_error(&reply, rel_path))
        }
    }
}

struct AndroidHostServices {
    roots: StorageRoots,
    earlier_settings: Option<String>,
    private_gallery_override: Option<PathBuf>,
    shared_gallery_folder: String,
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

    fn remember_theme(&self, theme: layer_ui::Theme) {
        ctk_android::set_starting_window_dark(theme == layer_ui::Theme::Dark);
    }

    fn system_status(&self) -> Option<layer_ui_owner::SystemStatus> {
        crate::system_status::read()
    }

    fn gallery_backend(
        &self,
        roots: Option<&layer_host::StorageRoots>,
    ) -> Option<Arc<dyn layer_ui_owner::GalleryBackend>> {
        let roots = roots?;
        if let Some(override_dir) = self
            .private_gallery_override
            .clone()
            .or_else(|| roots.test_gallery_override())
        {
            let mut folders = vec![layer_host::gallery::GalleryFolderRoot {
                id: layer_ui::gallery::FolderId::primary(),
                role: layer_ui::gallery::FolderRole::Primary,
                kind: layer_ui::gallery::GalleryFolderKind::Documents { folder_name: None },
                path: override_dir.clone(),
                access_override: None,
            }];
            let fallback = roots.fallback_gallery();
            if fallback != override_dir {
                folders.push(layer_host::gallery::GalleryFolderRoot {
                    id: layer_ui::gallery::FolderId::fallback(),
                    role: layer_ui::gallery::FolderRole::Fallback,
                    kind: layer_ui::gallery::GalleryFolderKind::OnDevice,
                    path: fallback,
                    access_override: None,
                });
            }
            let cache = layer_ui_owner::ThumbnailCache::new(roots.thumbnails());
            return Some(Arc::new(layer_ui_owner::NativeGalleryBackend::new(folders, cache).with_trash_root(roots.gallery_trash())));
        }
        Some(Arc::new(AndroidGalleryBackend::new(
            Arc::new(JniAndroidGalleryBridge),
            self.shared_gallery_folder.clone(),
            roots,
        )))
    }

    fn watch_gallery(
        &self,
        _roots: &[PathBuf],
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Option<Box<dyn Send + Sync>> {
        if self.private_gallery_override.is_some() {
            return None;
        }
        ctk_android::watch_gallery(wake)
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

fn run(
    roots: StorageRoots,
    vm: JavaVM,
    preferences: GlobalRef,
    private_gallery_override: Option<PathBuf>,
    shared_gallery_folder: String,
) {
    let earlier_settings = saved_preference(&vm, &preferences, "settings");
    let launched = GpuApp::launch_with_platform(
        APP_ID,
        INITIAL_LOGICAL_SIZE,
        Arc::new(AndroidHostServices {
            roots,
            earlier_settings,
            private_gallery_override,
            shared_gallery_folder,
        }),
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
            #[cfg(feature = "bench")]
            if let Some((relative, root)) = BENCH_PLAN.lock().ok().and_then(|mut plan| plan.take()) {
                use layer_ui_owner::bench::{BenchHost, BenchLaunch, PlanFile, ResultsDir};
                let results = ResultsDir::Under(root.join("results"));
                layer_ui_owner::bench::start(&app, BenchLaunch { plan: PlanFile::Under { root, relative }, results, close_when_done: false, replay: layer_ui_owner::bench::ReplayThread::sleeping(ctk_runtime::linux::raise_input_thread) }, BenchHost { platform: "android", app_id: APP_ID.into(), thermal: crate::system_status::thermal });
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

fn optional_jstring(env: &mut JNIEnv, value: &JString) -> Result<Option<String>, String> {
    if value.is_null() {
        return Ok(None);
    }
    env.get_string(value)
        .map(|text| {
            let s = String::from(text);
            (!s.is_empty()).then_some(s)
        })
        .map_err(|error| error.to_string())
}

fn storage_roots(
    env: &mut JNIEnv,
    files: &JString,
    no_backup: &JString,
    cache: &JString,
    storage_override: &JString,
) -> Result<(StorageRoots, Option<PathBuf>), String> {
    if let Some(override_dir) = optional_jstring(env, storage_override)? {
        let base = PathBuf::from(override_dir);
        let gallery = base.join("gallery");
        return Ok((StorageRoots::within(&base), Some(gallery)));
    }
    let mut path = |value: &JString| env.get_string(value).map(|text| PathBuf::from(String::from(text))).map_err(|error| error.to_string());
    let (files, no_backup, cache) = (path(files)?, path(no_backup)?, path(cache)?);
    let roots = StorageRoots::resolve(|| {
        Ok(StorageRoots::new(files.clone(), files, no_backup, cache.clone(), cache.join("temp")))
    })?;
    Ok((roots, None))
}

#[cfg(feature = "bench")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_gpu_GpuActivity_benchPlan<'local>(
    mut env: JNIEnv<'local>, _: JClass<'local>, relative: JString<'local>, root: JString<'local>,
) {
    ctk_android::jni_entry((), || {
        if let (Ok(Some(relative)), Ok(Some(root))) = (optional_jstring(&mut env, &relative), optional_jstring(&mut env, &root))
            && let Ok(mut slot) = BENCH_PLAN.lock()
        {
            *slot = Some((PathBuf::from(relative), PathBuf::from(root)));
        }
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
    package_name: JString<'local>,
    storage_override: JString<'local>,
    gallery_folder: JString<'local>,
) {
    ctk_android::jni_entry((), || {
        static LOGCAT: std::sync::Once = std::sync::Once::new();
        LOGCAT.call_once(|| crate::logcat::forward_stderr("CapyGpu"));
        if RUNNING.swap(true, Ordering::AcqRel) {
            return;
        }
        let launched = crate::system_memory::install(&mut env).and_then(|()| crate::system_status::install(&mut env)).and_then(|()| storage_roots(&mut env, &files, &no_backup, &cache, &storage_override)).and_then(|(roots, private_gallery_override)| {
            let pkg = optional_jstring(&mut env, &package_name)?.unwrap_or_else(|| APP_ID.to_owned());
            let folder_override = optional_jstring(&mut env, &gallery_folder)?;
            let shared_gallery_folder = android_shared_folder_name(
                &pkg,
                cfg!(feature = "release-identity"),
                folder_override.as_deref(),
            );
            let vm = env.get_java_vm().map_err(|error| error.to_string())?;
            let preferences = env.new_global_ref(&preferences).map_err(|error| error.to_string())?;
            std::thread::Builder::new()
                .name("capy-gpu-app".into())
                .spawn(move || run(roots, vm, preferences, private_gallery_override, shared_gallery_folder))
                .map(drop)
                .map_err(|error| error.to_string())
        });
        if let Err(cause) = launched {
            RUNNING.store(false, Ordering::Release);
            let _ = env.throw_new("java/lang/IllegalStateException", cause);
        }
    })
}
