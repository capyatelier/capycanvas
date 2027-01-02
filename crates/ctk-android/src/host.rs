use crate::a11y::AccessibilityState;
use crate::drag;
use crate::ime::EditorState;
use crate::insets::RawInsets;
use crate::lifecycle::{AndroidSample, Attachment, CurrentActivity, DrawableTarget, PlacementGeometry, PublishedView, SampleAction, SampleTracker, ViewEvent, WindowSlot, encode_sample_action};
use crate::motion::{EventQueue, JoinedView, MotionEvent};
use crate::services::{ChooserIntent, ClipContents};
use ctk::ModifierReports;
use ctk_runtime::ime::KeyboardRequest;
use ctk_runtime::services::{Completion, DataPayload, DragSession, DropPhase, FileChoice, FileHandle, PlatformFile, ReadSeek, ServiceError};
use ctk_runtime::state::{PinnedPresentation, PresentedHitSnapshot, RuntimeCore};
use jni::objects::{GlobalRef, JClass, JFloatArray, JIntArray, JLongArray, JObject, JObjectArray, JString, JValue, JValueOwned};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jfloat, jint, jlong};
use jni::{JNIEnv, JavaVM};
use raw_window_handle::{AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::collections::HashMap;
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    Canvas,
    Tooltip,
}

impl Layer {
    const ALL: [Self; 2] = [Self::Canvas, Self::Tooltip];

    fn index(self) -> usize {
        self as usize
    }
}

pub struct NativeWindow {
    window: WindowSlot<NonNull<ndk_sys::ANativeWindow>>,
    attachment: Arc<Attachment>,
}

unsafe impl Send for NativeWindow {}
unsafe impl Sync for NativeWindow {}

impl NativeWindow {
    pub fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(self.window.current().cast())),
        }
    }

    pub fn generation(&self) -> u64 {
        self.window.generation()
    }

    pub(crate) fn replace(&self, next: NonNull<ndk_sys::ANativeWindow>) {
        self.attachment.revoke();
        let old = self.attachment.with_window_idle(|| self.window.replace(next).0);
        unsafe { ndk_sys::ANativeWindow_release(old.as_ptr()) };
    }

    pub fn drawable_target(&self) -> Option<DrawableTarget> {
        self.attachment.drawable_target()
    }

    pub fn set_wake(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.attachment.set_wake(wake);
    }

    pub fn present_if_permitted(&self, expected: DrawableTarget, present: &mut dyn FnMut()) -> bool {
        self.attachment.present_if_permitted(expected, present)
    }

    pub fn use_window_if_permitted(&self, expected: DrawableTarget, work: &mut dyn FnMut()) -> bool {
        self.attachment.use_window_if_permitted(expected, work)
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        unsafe { ndk_sys::ANativeWindow_release(self.window.current().as_ptr()) };
    }
}

pub(crate) enum ShellEvent {
    View(ViewEvent),
    Motion(MotionEvent, Option<PinnedPresentation>),
    Drop { drag: DragSession, phase: DropPhase, physical: [f32; 2], files: Option<Vec<FileHandle>> },
    Ime(ctk_runtime::ime::ImeEdit),
    Key(ctk::KeyEvent),
    Locales,
    TouchSettings,
    Appearance,
    Platform(ctk_runtime::lifecycle::PlatformEvent),
    Focus(bool),
    Back,
    BackGesture(ctk_runtime::router::BackGesturePhase),
}

pub(crate) trait Wake: Send + Sync {
    fn wake(&self);
}

#[derive(Default)]
struct Inbox {
    tracker: SampleTracker,
    touch_settings: crate::services::TouchSettingsSnapshot,
    dark: Option<bool>,
    drag: DragSession,
    queue: EventQueue<ShellEvent>,
    wake: Option<Arc<dyn Wake>>,
}

#[derive(Default)]
struct Choices {
    next: i32,
    pending: HashMap<i32, Completion<FileChoice>>,
}

pub(crate) struct Host {
    attachment: Arc<Attachment>,
    current: CurrentActivity,
    vm: JavaVM,
    shell: GlobalRef,
    windows: [Arc<NativeWindow>; Layer::ALL.len()],
    inbox: Mutex<Inbox>,
    accessibility: Mutex<Weak<Mutex<AccessibilityState>>>,
    choices: Mutex<Choices>,
    modifier_reports: Mutex<ModifierReports>,
}

static HOST: OnceLock<Host> = OnceLock::new();
pub type OpenedFilesSink = Box<dyn Fn(Vec<FileHandle>) + Send + Sync>;
static OPENED: Mutex<(Vec<FileHandle>, Option<OpenedFilesSink>)> = Mutex::new((Vec::new(), None));
static GALLERY_WATCH: Mutex<Option<Arc<dyn Fn() + Send + Sync>>> = Mutex::new(None);

struct AndroidGalleryWatchGuard;

impl Drop for AndroidGalleryWatchGuard {
    fn drop(&mut self) {
        *GALLERY_WATCH.lock().unwrap() = None;
        if let Ok(host) = host() {
            host.call_static("galleryStopWatch", "()V", &[]);
        }
    }
}

pub fn set_starting_window_dark(dark: bool) {
    if let Ok(host) = host() {
        host.call_static("setStartingWindowDark", "(Z)V", &[JValue::Bool(dark.into())]);
    }
}

pub fn set_desired_hdr_headroom(headroom: f32) {
    if let Ok(host) = host() {
        host.call_static("setDesiredHdrHeadroom", "(F)V", &[JValue::Float(headroom)]);
    }
}

pub fn watch_gallery(wake: Arc<dyn Fn() + Send + Sync>) -> Option<Box<dyn Send + Sync>> {
    let host = host().ok()?;
    *GALLERY_WATCH.lock().unwrap() = Some(wake);
    host.call_static("galleryStartWatch", "()V", &[]);
    Some(Box::new(AndroidGalleryWatchGuard))
}

pub fn gallery_has_saf_tree(tree_uri: &str) -> bool {
    let Ok(host) = host() else {
        return false;
    };
    host.with_env(|env| {
        let uri = env.new_string(tree_uri)?;
        host.call(env, "galleryHasSafTree", "(Ljava/lang/String;)Z", &[JValue::Object(&uri)])?.z()
    })
    .unwrap_or(false)
}

pub fn gallery_list(folder_name: &str, tree_uri: Option<&str>) -> Result<Vec<String>, String> {
    let host = host()?;
    host.with_env(|env| {
        let folder = env.new_string(folder_name)?;
        let tree = optional_string(env, tree_uri)?;
        let rows = host
            .call(
                env,
                "galleryList",
                "(Ljava/lang/String;Ljava/lang/String;)[Ljava/lang/String;",
                &[JValue::Object(&folder), JValue::Object(&tree)],
            )?
            .l()?;
        Ok(strings(env, &JObjectArray::from(rows)))
    })
    .ok_or_else(|| "Android gallery listing failed".to_owned())
}

pub fn gallery_open_read(uri: &str) -> std::io::Result<std::fs::File> {
    host().map_err(std::io::Error::other)?.open_content(uri, "r")
}

pub fn gallery_write_from_file(
    folder_name: &str,
    tree_uri: Option<&str>,
    rel_path: &str,
    temp_path: &str,
    no_replace: bool,
) -> Result<String, String> {
    let host = host()?;
    host.with_env(|env| {
        let folder = env.new_string(folder_name)?;
        let tree = optional_string(env, tree_uri)?;
        let rel = env.new_string(rel_path)?;
        let temp = env.new_string(temp_path)?;
        let reply = host
            .call(
                env,
                "galleryWriteFromFile",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)Ljava/lang/String;",
                &[
                    JValue::Object(&folder),
                    JValue::Object(&tree),
                    JValue::Object(&rel),
                    JValue::Object(&temp),
                    JValue::Bool(no_replace.into()),
                ],
            )?
            .l()?;
        Ok(String::from(env.get_string(&JString::from(reply))?))
    })
    .ok_or_else(|| "Android gallery write failed".to_owned())
}

pub fn gallery_rename(
    folder_name: &str,
    tree_uri: Option<&str>,
    from_rel: &str,
    to_rel: &str,
    no_replace: bool,
) -> Result<String, String> {
    let host = host()?;
    host.with_env(|env| {
        let folder = env.new_string(folder_name)?;
        let tree = optional_string(env, tree_uri)?;
        let from = env.new_string(from_rel)?;
        let to = env.new_string(to_rel)?;
        let reply = host
            .call(
                env,
                "galleryRename",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)Ljava/lang/String;",
                &[
                    JValue::Object(&folder),
                    JValue::Object(&tree),
                    JValue::Object(&from),
                    JValue::Object(&to),
                    JValue::Bool(no_replace.into()),
                ],
            )?
            .l()?;
        Ok(String::from(env.get_string(&JString::from(reply))?))
    })
    .ok_or_else(|| "Android gallery rename failed".to_owned())
}

pub fn gallery_remove(
    folder_name: &str,
    tree_uri: Option<&str>,
    rel_path: &str,
    recursive: bool,
) -> Result<String, String> {
    let host = host()?;
    host.with_env(|env| {
        let folder = env.new_string(folder_name)?;
        let tree = optional_string(env, tree_uri)?;
        let rel = env.new_string(rel_path)?;
        let reply = host
            .call(
                env,
                "galleryRemove",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)Ljava/lang/String;",
                &[
                    JValue::Object(&folder),
                    JValue::Object(&tree),
                    JValue::Object(&rel),
                    JValue::Bool(recursive.into()),
                ],
            )?
            .l()?;
        Ok(String::from(env.get_string(&JString::from(reply))?))
    })
    .ok_or_else(|| "Android gallery remove failed".to_owned())
}

pub fn gallery_mkdir(
    folder_name: &str,
    tree_uri: Option<&str>,
    rel_path: &str,
) -> Result<String, String> {
    let host = host()?;
    host.with_env(|env| {
        let folder = env.new_string(folder_name)?;
        let tree = optional_string(env, tree_uri)?;
        let rel = env.new_string(rel_path)?;
        let reply = host
            .call(
                env,
                "galleryMkdir",
                "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[
                    JValue::Object(&folder),
                    JValue::Object(&tree),
                    JValue::Object(&rel),
                ],
            )?
            .l()?;
        Ok(String::from(env.get_string(&JString::from(reply))?))
    })
    .ok_or_else(|| "Android gallery folder creation failed".to_owned())
}

pub fn forward_opened_files(sink: Option<OpenedFilesSink>) {
    let mut opened = OPENED.lock().unwrap();
    if let Some(sink) = &sink {
        let waiting = std::mem::take(&mut opened.0);
        if !waiting.is_empty() { sink(waiting); }
    }
    opened.1 = sink;
}

fn open_files(files: Vec<FileHandle>) {
    let mut opened = OPENED.lock().unwrap();
    match &opened.1 {
        Some(sink) => sink(files),
        None => opened.0.extend(files),
    }
}

pub(crate) fn content_file(uri: String, name: String) -> FileHandle {
    FileHandle::new(ContentFile { uri, name, opened: None })
}

pub(crate) fn host() -> Result<&'static Host, String> {
    HOST.get().ok_or_else(|| "The Android shell has no surfaces yet".into())
}

impl Host {
    pub(crate) fn window(&self, layer: Layer) -> Arc<NativeWindow> {
        Arc::clone(&self.windows[layer.index()])
    }

    pub(crate) fn present_attached(&self, present: &mut dyn FnMut()) -> bool {
        self.attachment.present_attached(present)
    }

    pub(crate) fn density(&self) -> f32 {
        self.inbox.lock().unwrap().tracker.last_published().map_or(1.0, |sample| sample.density)
    }

    pub(crate) fn touch_settings(&self) -> crate::services::TouchSettingsSnapshot {
        self.inbox.lock().unwrap().touch_settings
    }

    fn update_touch_settings(&self, next: crate::services::TouchSettingsSnapshot) {
        let mut inbox = self.inbox.lock().unwrap();
        if inbox.touch_settings == next { return; }
        inbox.touch_settings = next;
        if let Some(wake) = inbox.wake.clone() && inbox.queue.push(ShellEvent::TouchSettings) {
            drop(inbox);
            wake.wake();
        }
    }

    pub(crate) fn dark(&self) -> Option<bool> {
        self.inbox.lock().unwrap().dark
    }

    fn update_dark(&self, next: Option<bool>) {
        let mut inbox = self.inbox.lock().unwrap();
        if inbox.dark == next { return; }
        inbox.dark = next;
        if let Some(wake) = inbox.wake.clone() && inbox.queue.push(ShellEvent::Appearance) {
            drop(inbox);
            wake.wake();
        }
    }

    pub(crate) fn connect(&self, wake: Arc<dyn Wake>, shared: Arc<RuntimeCore>) -> Result<(PublishedView, u64, bool), String> {
        let mut inbox = self.inbox.lock().unwrap();
        let initial = inbox
            .tracker
            .initial_view(&self.attachment)
            .ok_or_else(|| "The Android shell has no published view yet".to_owned())?;
        inbox.wake = Some(wake);
        let dropped = inbox.queue.connect(shared);
        drop(inbox);
        drop(dropped);
        Ok(initial)
    }

    pub(crate) fn disconnect(&self) {
        let mut inbox = self.inbox.lock().unwrap();
        inbox.wake = None;
        let dropped = inbox.queue.disconnect();
        drop(inbox);
        drop(dropped);
    }

    pub(crate) fn take_events(&self) -> Vec<ShellEvent> {
        self.inbox.lock().unwrap().queue.take()
    }

    fn push_view_event(inbox: &mut Inbox, event: ViewEvent) -> Option<Arc<dyn Wake>> {
        inbox.wake.clone().filter(|_| inbox.queue.push(ShellEvent::View(event)))
    }

    fn post(&self, event: ShellEvent) {
        let mut inbox = self.inbox.lock().unwrap();
        if let Some(wake) = inbox.wake.clone() && inbox.queue.push(event) {
            drop(inbox);
            wake.wake();
        }
    }

    fn post_motion(&self, event: MotionEvent) {
        let press_down = event.has_press_down();
        let mut inbox = self.inbox.lock().unwrap();
        if let Some(wake) = inbox.wake.clone()
            && inbox.queue.push_motion(press_down, |pinned| ShellEvent::Motion(event, pinned))
        {
            drop(inbox);
            wake.wake();
        }
    }

    fn join_motion(&self, view: JoinedView, event: MotionEvent) {
        let (press_down, order) = (event.has_press_down(), event.order());
        let mut inbox = self.inbox.lock().unwrap();
        if let Some(wake) = inbox.wake.clone()
            && inbox.queue.join_motion(view, order, press_down, |pinned| ShellEvent::Motion(event, pinned))
        {
            drop(inbox);
            wake.wake();
        }
    }

    fn join_prediction(&self, event: MotionEvent) {
        let refused = self.inbox.lock().unwrap().queue.join_prediction(ShellEvent::Motion(event, None));
        drop(refused);
    }

    fn flush_motion(&self, presence: i32) -> bool {
        let mut inbox = self.inbox.lock().unwrap();
        let flushed = inbox.queue.flush(presence);
        let wake = inbox.wake.clone().filter(|_| flushed.ready);
        drop(inbox);
        if let Some(wake) = wake { wake.wake(); }
        flushed.waiting
    }

    fn discard_motion(&self, presence: i32) {
        let mut inbox = self.inbox.lock().unwrap();
        let (discarded, ready) = inbox.queue.discard(presence);
        let wake = inbox.wake.clone().filter(|_| ready);
        drop(inbox);
        drop(discarded);
        if let Some(wake) = wake { wake.wake(); }
    }

    fn drag(&self, action: i32, physical: [f32; 2], mime_types: Vec<String>) -> bool {
        let drag = {
            let mut inbox = self.inbox.lock().unwrap();
            if action == drag::ACTION_DRAG_STARTED { inbox.drag = drag::started(&mime_types); }
            inbox.drag.clone()
        };
        match drag::phase(action) {
            Some(DropPhase::Drop) => return drag.accepts(),
            Some(phase) if drag.wanted() => self.post(ShellEvent::Drop { drag: drag.clone(), phase, physical, files: None }),
            _ => {}
        }
        drag.wanted()
    }

    fn dropped(&self, physical: [f32; 2], files: Vec<FileHandle>) {
        let drag = self.inbox.lock().unwrap().drag.clone();
        self.post(ShellEvent::Drop { drag, phase: DropPhase::Drop, physical, files: Some(files) });
    }

    pub(crate) fn open_content(&self, uri: &str, mode: &str) -> std::io::Result<std::fs::File> {
        let failed = |error: jni::errors::Error| std::io::Error::other(error.to_string());
        let mut env = self.vm.attach_current_thread_permanently().map_err(failed)?;
        let (address, mode) = (env.new_string(uri).map_err(failed)?, env.new_string(mode).map_err(failed)?);
        let class: &JClass = self.shell.as_obj().into();
        let opened = env.call_static_method(class, "openContent", "(Ljava/lang/String;Ljava/lang/String;)I",
            &[JValue::Object(&address), JValue::Object(&mode)]).and_then(|fd| fd.i());
        if opened.is_err() {
            let _ = env.exception_clear();
        }
        match opened.map_err(failed)? {
            fd if fd >= 0 => Ok(unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) }),
            -2 => Err(crate::documents::not_found(uri)),
            _ => Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The dropped file can no longer be read")),
        }
    }

    pub(crate) fn place_tooltip(&self, origin: [i32; 2], size: [u32; 2], visible: bool) {
        self.call_static("placeTooltip", "(IIIIZ)V", &[
            JValue::Int(origin[0]),
            JValue::Int(origin[1]),
            JValue::Int(size[0].max(1) as jint),
            JValue::Int(size[1].max(1) as jint),
            JValue::Bool(visible.into()),
        ]);
    }

    pub(crate) fn languages(&self) -> Vec<String> {
        self.with_env(|env| {
            let list = env.call_static_method("android/os/LocaleList", "getDefault", "()Landroid/os/LocaleList;", &[])?.l()?;
            let tags = env.call_method(&list, "toLanguageTags", "()Ljava/lang/String;", &[])?.l()?;
            env.get_string(&JString::from(tags)).map(|tags| crate::locale_tags(&String::from(tags)))
        }).unwrap_or_default()
    }

    pub(crate) fn set_text_input(&self, editor: &EditorState, keyboard: Option<KeyboardRequest>) {
        let Ok(env) = self.vm.attach_current_thread_permanently() else { return };
        let Ok(text) = env.new_string(&editor.text) else {
            let _ = env.exception_clear();
            return;
        };
        self.call_static("setTextInput", "(ZIILjava/lang/String;IIIIZZZ)V", &[
            JValue::Bool(editor.enabled.into()),
            JValue::Int(editor.input_type),
            JValue::Int(editor.ime_options),
            JValue::Object(&text),
            JValue::Int(editor.selection[0]),
            JValue::Int(editor.selection[1]),
            JValue::Int(editor.composing[0]),
            JValue::Int(editor.composing[1]),
            JValue::Bool((keyboard == Some(KeyboardRequest::Show)).into()),
            JValue::Bool((keyboard == Some(KeyboardRequest::Hide)).into()),
            JValue::Bool(editor.reset.into()),
        ]);
    }

    pub(crate) fn serve_accessibility(&self, state: &Arc<Mutex<AccessibilityState>>) {
        *self.accessibility.lock().unwrap() = Arc::downgrade(state);
    }

    pub(crate) fn raise_accessibility_events(&self) {
        self.call_static("raiseAccessibilityEvents", "()V", &[]);
    }

    fn accessibility(&self) -> Option<Arc<Mutex<AccessibilityState>>> {
        self.accessibility.lock().unwrap().upgrade()
    }

    pub(crate) fn finish(&self) {
        self.call_static("finish", "()V", &[]);
    }

    pub(crate) fn move_to_back(&self) {
        self.call_static("moveToBack", "()V", &[]);
    }

    pub(crate) fn set_back_enabled(&self, enabled: bool) {
        self.call_static("setBackEnabled", "(Z)V", &[JValue::Bool(enabled.into())]);
    }

    pub(crate) fn set_system_bars(&self, bars: ctk_runtime::state::SystemBars) {
        self.call_static(
            "setSystemBars",
            "(ZZ)V",
            &[JValue::Bool(bars.status_visible.into()), JValue::Bool(bars.light_icons.into())],
        );
    }

    pub(crate) fn set_system_gesture_exclusions(&self, rects: &[ctk_scene::Rect], scale: f64) {
        let coords = crate::insets::exclusion_coords(rects.iter().map(|r| [r.x, r.y, r.width, r.height]), scale);
        let _ = self.with_env(|env| {
            let array = env.new_int_array(coords.len() as jint)?;
            if !coords.is_empty() {
                env.set_int_array_region(&array, 0, &coords)?;
            }
            self.call(env, "setSystemGestureExclusions", "([I)V", &[JValue::Object(&array)]).map(drop)
        });
    }

    pub(crate) fn set_adjustment_bounds(&self, snapshot: &PresentedHitSnapshot, coords: &[i32]) {
        let _ = self.with_env(|env| {
            let array = env.new_int_array(coords.len() as jint)?;
            if !coords.is_empty() {
                env.set_int_array_region(&array, 0, coords)?;
            }
            self.call(env, "setAdjustmentBounds", "(JJJ[I)V", &[
                JValue::Long(snapshot.geometry_generation as jlong),
                JValue::Long(snapshot.scene_seq as jlong),
                JValue::Long(snapshot.sample_seq as jlong),
                JValue::Object(&array),
            ]).map(drop)
        });
    }

    pub(crate) fn choose_files(&self, intent: ChooserIntent, done: Completion<FileChoice>) {
        let id = self.await_choice(done);
        let started = self.with_env(|env| {
            let name = env.new_string(&intent.name)?;
            let mime_types = string_array(env, intent.mime_types.iter().copied())?;
            let initial = match &intent.initial_uri {
                Some(uri) => JObject::from(env.new_string(uri)?),
                None => JObject::null(),
            };
            self.call(env, "chooseFiles", "(IZZZLjava/lang/String;[Ljava/lang/String;Ljava/lang/String;)V", &[
                JValue::Int(id), JValue::Bool(intent.save.into()), JValue::Bool(intent.folder.into()),
                JValue::Bool(intent.multiple.into()),
                JValue::Object(&name), JValue::Object(&mime_types), JValue::Object(&initial),
            ]).map(drop)
        });
        if started.is_none() {
            self.refuse_choice(id, "Android could not open the file picker");
        }
    }

    pub(crate) fn choose_photos(&self, done: Completion<FileChoice>) {
        let id = self.await_choice(done);
        if self.with_env(|env| self.call(env, "choosePhotos", "(I)V", &[JValue::Int(id)]).map(drop)).is_none() {
            self.refuse_choice(id, "Android could not open the photo picker");
        }
    }

    fn await_choice(&self, done: Completion<FileChoice>) -> i32 {
        let mut choices = self.choices.lock().unwrap();
        choices.next = choices.next.wrapping_add(1) & 0xff;
        let id = choices.next;
        choices.pending.insert(id, done);
        id
    }

    pub(crate) fn open_uri(&self, uri: &str) -> Result<(), ServiceError> {
        self.with_env(|env| {
            let uri = env.new_string(uri)?;
            self.call(env, "openUri", "(Ljava/lang/String;)Z", &[JValue::Object(&uri)])?.z()
        }).filter(|&opened| opened).map(drop).ok_or_else(|| ServiceError::Failed("Android could not open the link".into()))
    }

    fn can_write_content(&self, uri: &str) -> bool {
        self.with_env(|env| {
            let uri = env.new_string(uri)?;
            self.call(env, "canWriteContent", "(Ljava/lang/String;)Z", &[JValue::Object(&uri)])?.z()
        }).unwrap_or(false)
    }

    pub(crate) fn release_folder_permission(&self, uri: &str) {
        let _ = self.with_env(|env| {
            let uri = env.new_string(uri)?;
            self.call(env, "releaseFolderPermission", "(Ljava/lang/String;)V", &[JValue::Object(&uri)]).map(drop)
        });
    }

    fn take_choice(&self, id: i32) -> Option<Completion<FileChoice>> {
        self.choices.lock().unwrap().pending.remove(&id)
    }

    fn refuse_choice(&self, id: i32, reason: &str) {
        if let Some(done) = self.take_choice(id) {
            done(Err(ServiceError::Failed(reason.into())));
        }
    }

    pub(crate) fn clipboard_types(&self) -> (Option<String>, Vec<String>) {
        let fields = self.with_env(|env| {
            let fields = self.call(env, "clipboardTypes", "()[Ljava/lang/String;", &[])?.l()?;
            Ok(nullable_strings(env, &JObjectArray::from(fields)))
        }).unwrap_or_default();
        let mut fields = fields.into_iter();
        (fields.next().flatten().filter(|app| !app.is_empty()), fields.flatten().collect())
    }

    pub(crate) fn clipboard_contents(&self) -> ClipContents {
        let fields = self.with_env(|env| {
            let fields = self.call(env, "clipboardRead", "()[Ljava/lang/String;", &[])?.l()?;
            Ok(nullable_strings(env, &JObjectArray::from(fields)))
        }).unwrap_or_default();
        crate::services::clip_contents(&fields)
    }

    pub(crate) fn write_clipboard(&self, payload: &DataPayload) -> Result<(), String> {
        let written = self.with_env(|env| {
            let text = optional_string(env, payload.text.as_deref())?;
            let png = match &payload.png {
                Some(png) => JObject::from(env.byte_array_from_slice(png)?),
                None => JObject::null(),
            };
            let app_type = optional_string(env, payload.app.as_ref().map(|app| app.media_type))?;
            let app_hex = optional_string(env, payload.app.as_ref().map(|app| crate::services::to_hex(&app.bytes)).as_deref())?;
            self.call(env, "clipboardWrite", "(Ljava/lang/String;[BLjava/lang/String;Ljava/lang/String;)Z", &[
                JValue::Object(&text), JValue::Object(&png), JValue::Object(&app_type), JValue::Object(&app_hex),
            ])?.z()
        });
        match written {
            Some(true) => Ok(()),
            _ => Err("Android did not accept the copy".into()),
        }
    }

    pub(crate) fn share_files(&self, files: &[(String, Vec<u8>)]) -> Result<(), ServiceError> {
        let shared = self.with_env(|env| {
            let names = env.new_object_array(files.len() as jint, "java/lang/String", JObject::null())?;
            let payloads = env.new_object_array(files.len() as jint, "[B", JObject::null())?;
            for (i, (name, bytes)) in files.iter().enumerate() {
                env.set_object_array_element(&names, i as jint, env.new_string(name)?)?;
                env.set_object_array_element(&payloads, i as jint, env.byte_array_from_slice(bytes)?)?;
            }
            self.call(env, "shareFiles", "([Ljava/lang/String;[[B)Z", &[JValue::Object(&names), JValue::Object(&payloads)])?.z()
        });
        match shared {
            Some(true) => Ok(()),
            _ => Err(ServiceError::Failed("Android could not open the share sheet".into())),
        }
    }

    fn call<'local>(&self, env: &mut JNIEnv<'local>, name: &str, signature: &str, args: &[JValue]) -> jni::errors::Result<JValueOwned<'local>> {
        let class: &JClass = self.shell.as_obj().into();
        env.call_static_method(class, name, signature, args)
    }

    fn with_env<T>(&self, body: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<T>) -> Option<T> {
        let mut env = self.vm.attach_current_thread_permanently().ok()?;
        let result = env.with_local_frame(16, |env| body(env));
        if result.is_err() {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
        result.ok()
    }

    fn call_static(&self, name: &str, signature: &str, args: &[JValue]) {
        self.with_env(|env| self.call(env, name, signature, args).map(drop));
    }
}

fn string_array<'local, 'a>(env: &mut JNIEnv<'local>, items: impl ExactSizeIterator<Item = &'a str>) -> jni::errors::Result<JObjectArray<'local>> {
    let array = env.new_object_array(items.len() as jint, "java/lang/String", JObject::null())?;
    for (index, item) in items.enumerate() {
        let item = env.new_string(item)?;
        env.set_object_array_element(&array, index as jint, item)?;
    }
    Ok(array)
}

fn optional_string<'local>(env: &mut JNIEnv<'local>, text: Option<&str>) -> jni::errors::Result<JObject<'local>> {
    text.map_or(Ok(JObject::null()), |text| env.new_string(text).map(JObject::from))
}

fn nullable_strings(env: &mut JNIEnv, array: &JObjectArray) -> Vec<Option<String>> {
    if array.is_null() { return Vec::new(); }
    let length = env.get_array_length(array).unwrap_or(0);
    (0..length).map(|index| {
        let item = env.get_object_array_element(array, index).ok().filter(|item| !item.is_null())?;
        env.get_string(&JString::from(item)).ok().map(String::from)
    }).collect()
}

fn attach(env: &mut JNIEnv, class: &JClass, surfaces: &JObjectArray) -> Result<(), String> {
    let error = |error: jni::errors::Error| error.to_string();
    let attachment = Arc::new(Attachment::default());
    let mut windows = Vec::with_capacity(Layer::ALL.len());
    for layer in Layer::ALL {
        let surface = env.get_object_array_element(surfaces, layer.index() as jint).map_err(error)?;
        let window = unsafe { ndk_sys::ANativeWindow_fromSurface(env.get_native_interface().cast(), surface.as_raw().cast()) };
        let window = NonNull::new(window).ok_or("Android did not provide a layer surface")?;
        windows.push(Arc::new(NativeWindow { window: WindowSlot::new(window), attachment: Arc::clone(&attachment) }));
    }
    let host = Host {
        attachment,
        current: CurrentActivity::default(),
        vm: env.get_java_vm().map_err(error)?,
        shell: env.new_global_ref(class).map_err(error)?,
        windows: windows.try_into().map_err(|_| "Android provided the wrong number of layers")?,
        inbox: Mutex::default(),
        accessibility: Mutex::default(),
        choices: Mutex::default(),
        modifier_reports: Mutex::default(),
    };
    HOST.set(host).map_err(|_| "The Android shell is already attached".into())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAttach<'local>(
    mut env: JNIEnv<'local>,
    class: JClass<'local>,
    surfaces: JObjectArray<'local>,
) {
    crate::jni_entry((), || {
        if let Err(cause) = attach(&mut env, &class, &surfaces) {
            let _ = env.throw_new("java/lang/IllegalStateException", cause);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeRevoke(
    _: JNIEnv,
    _: JClass,
    activity: jint,
    detached: jboolean,
) -> jboolean {
    crate::jni_entry(JNI_FALSE, || {
        let Some(host) = HOST.get().filter(|host| host.current.admits(activity)) else {
            return JNI_FALSE;
        };
        let wake = {
            let mut inbox = host.inbox.lock().unwrap();
            inbox
                .tracker
                .revoke(&host.attachment, detached != JNI_FALSE)
                .and_then(|event| Host::push_view_event(&mut inbox, event))
        };
        if let Some(wake) = wake { wake.wake(); }
        JNI_TRUE
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeRevokeCanvas(
    _: JNIEnv,
    _: JClass,
    wait: jboolean,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get() else { return };
        let wake = {
            let mut inbox = host.inbox.lock().unwrap();
            inbox
                .tracker
                .revoke(&host.attachment, false)
                .and_then(|event| Host::push_view_event(&mut inbox, event))
        };
        if wait != JNI_FALSE {
            host.attachment.wait_window_idle();
        }
        if let Some(wake) = wake { wake.wake(); }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeReplaceCanvasSurface<'local>(
    env: JNIEnv<'local>,
    _: JClass<'local>,
    surface: JObject<'local>,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get() else { return };
        let window = unsafe { ndk_sys::ANativeWindow_fromSurface(env.get_native_interface().cast(), surface.as_raw().cast()) };
        let Some(window) = NonNull::new(window) else { return };
        let wake = {
            let mut inbox = host.inbox.lock().unwrap();
            inbox
                .tracker
                .revoke(&host.attachment, false)
                .and_then(|event| Host::push_view_event(&mut inbox, event))
        };
        host.windows[Layer::Canvas.index()].replace(window);
        if let Some(wake) = wake { wake.wake(); }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeSample<'local>(
    env: JNIEnv<'local>,
    _: JClass<'local>,
    activity: jint,
    ints: JIntArray<'local>,
    floats: JFloatArray<'local>,
    bars_visible: jboolean,
) -> JLongArray<'local> {
    crate::jni_entry(JObject::null().into(), || {
        let Some(host) = HOST.get().filter(|host| host.current.admits(activity)) else {
            return JObject::null().into();
        };
        let mut raw_ints = [0i32; 10];
        let mut raw_floats = [0f32; 26];
        if env.get_int_array_region(&ints, 0, &mut raw_ints).is_err()
            || env.get_float_array_region(&floats, 0, &mut raw_floats).is_err()
        {
            return JObject::null().into();
        }
        let sample = AndroidSample {
            placement: PlacementGeometry {
                display_id: raw_ints[0],
                rotation: raw_ints[1] as u32,
                physical: [raw_ints[2].max(0) as u32, raw_ints[3].max(0) as u32],
                display_bounds: [raw_ints[4].max(0) as u32, raw_ints[5].max(0) as u32],
                screen_origin: [raw_ints[6], raw_ints[7]],
                root_origin: [raw_ints[8], raw_ints[9]],
            },
            density: raw_floats[0],
            xdpi: raw_floats[1],
            ydpi: raw_floats[2],
            refresh_hz: raw_floats[3],
            insets: RawInsets {
                safe_area_px: [raw_floats[4], raw_floats[5], raw_floats[6], raw_floats[7]],
                cutout_px: [raw_floats[8], raw_floats[9], raw_floats[10], raw_floats[11]],
                system_bars_px: [raw_floats[12], raw_floats[13], raw_floats[14], raw_floats[15]],
                keyboard_px: raw_floats[16],
                corners_px: [raw_floats[17], raw_floats[18], raw_floats[19], raw_floats[20]],
                system_gestures_px: [raw_floats[21], raw_floats[22], raw_floats[23], raw_floats[24]],
                system_bars_visible: bars_visible != JNI_FALSE,
                status_bar_top_px: raw_floats[25],
            },
        };
        let (action, wake) = {
            let mut inbox = host.inbox.lock().unwrap();
            let action = inbox.tracker.begin_sample(&host.attachment, sample);
            let wake = match action {
                SampleAction::Event(event) => Host::push_view_event(&mut inbox, event),
                SampleAction::Unchanged | SampleAction::Place(_) => None,
            };
            (action, wake)
        };
        if let Some(wake) = wake { wake.wake(); }
        let Some(packed) = encode_sample_action(action) else {
            return JObject::null().into();
        };
        let Ok(out) = env.new_long_array(packed.len() as jint) else {
            return JObject::null().into();
        };
        if env.set_long_array_region(&out, 0, &packed).is_err() {
            return JObject::null().into();
        }
        out
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeCommitPlacement(
    _: JNIEnv,
    _: JClass,
    activity: jint,
    generation: jlong,
    applied: jboolean,
) -> jboolean {
    crate::jni_entry(JNI_FALSE, || {
        let Some(host) = HOST.get().filter(|host| host.current.admits(activity)) else { return JNI_FALSE };
        let generation = generation.max(0) as u64;
        let (committed, wake) = {
            let mut inbox = host.inbox.lock().unwrap();
            let event = inbox.tracker.commit_placement(&host.attachment, generation, applied != JNI_FALSE);
            let committed = matches!(event, Some(ViewEvent::Published(_)));
            let wake = event.and_then(|event| Host::push_view_event(&mut inbox, event));
            (committed, wake)
        };
        if let Some(wake) = wake { wake.wake(); }
        if committed { JNI_TRUE } else { JNI_FALSE }
    })
}

#[allow(clippy::too_many_arguments)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeMotion<'local>(
    env: JNIEnv<'local>,
    _: JClass<'local>,
    joined_presence: jint,
    from_panel: jboolean,
    event: JObject<'local>,
    classification: jint,
    predicted: jboolean,
    prediction_available: jboolean,
    display_rotation: jint,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get() else { return };
        let receipt_ns = ctk_runtime::linux::monotonic_ns();
        let event = MotionEvent::from_java(
            &env,
            &event,
            classification,
            receipt_ns,
            predicted != 0,
            prediction_available != 0,
            display_rotation,
        );
        match event {
            None => host.inbox.lock().unwrap().queue.refuse_prediction(),
            Some(event) if joined_presence == 0 => host.post_motion(event),
            Some(event) if event.predicted => host.join_prediction(event),
            Some(event) => host.join_motion(JoinedView { presence: joined_presence, from_panel: from_panel != JNI_FALSE }, event),
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeFlushMotion(
    _: JNIEnv,
    _: JClass,
    presence: jint,
    discard: jboolean,
) -> jboolean {
    crate::jni_entry(JNI_FALSE, || {
        let Some(host) = HOST.get() else { return JNI_FALSE };
        if discard != JNI_FALSE {
            host.discard_motion(presence);
            return JNI_FALSE;
        }
        host.flush_motion(presence).into()
    })
}

struct ContentFile {
    uri: String,
    name: String,
    opened: Option<std::fs::File>,
}

impl PlatformFile for ContentFile {
    fn name(&self) -> &str { &self.name }
    fn uri(&self) -> &str { &self.uri }
    fn local_path(&self) -> Option<&std::path::Path> { None }
    fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> {
        Ok(Box::new(match &self.opened {
            Some(file) => file.try_clone()?,
            None => host().map_err(std::io::Error::other)?.open_content(&self.uri, "r")?,
        }))
    }
    fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        Ok(Box::new(host().map_err(std::io::Error::other)?.open_content(&self.uri, "rwt")?))
    }
    fn request_write_access(&self, _ask: bool, done: Completion<()>) {
        done(host().map_err(ServiceError::Failed).and_then(|host| if host.can_write_content(&self.uri) { Ok(()) } else { Err(ServiceError::Denied) }));
    }
    fn current(&self, done: Completion<FileHandle>) {
        let opened = host().map_err(std::io::Error::other).and_then(|host| host.open_content(&self.uri, "r"));
        done(opened.map(|file| FileHandle::new(Self { uri: self.uri.clone(), name: self.name.clone(), opened: Some(file) }))
            .map_err(|error| if error.kind() == std::io::ErrorKind::NotFound { ServiceError::NotFound } else { ServiceError::Failed(error.to_string()) }));
    }
}

fn strings(env: &mut JNIEnv, array: &JObjectArray) -> Vec<String> {
    nullable_strings(env, array).into_iter().flatten().collect()
}

fn content_files(env: &mut JNIEnv, uris: &JObjectArray, names: &JObjectArray) -> Vec<FileHandle> {
    strings(env, uris).into_iter().zip(strings(env, names)).map(|(uri, name)| content_file(uri, name)).collect()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeDrag<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    action: jint,
    x: jfloat,
    y: jfloat,
    mime_types: JObjectArray<'local>,
) -> jboolean {
    crate::jni_entry(0, || {
        let Some(host) = HOST.get() else { return 0 };
        host.drag(action, [x, y], strings(&mut env, &mime_types)).into()
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeDropped<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    x: jfloat,
    y: jfloat,
    uris: JObjectArray<'local>,
    names: JObjectArray<'local>,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get() else { return };
        let files = content_files(&mut env, &uris, &names);
        host.dropped([x, y], files);
    })
}
#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeChosen<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    id: jint,
    opens: jboolean,
    uris: JObjectArray<'local>,
    names: JObjectArray<'local>,
    taken: jni::objects::JLongArray<'local>,
) {
    crate::jni_entry((), || {
        let choice = if uris.is_null() { FileChoice::Cancelled } else {
            let length = env.get_array_length(&taken).unwrap_or(0).max(0) as usize;
            let mut taken_ms = vec![0; length];
            if env.get_long_array_region(&taken, 0, &mut taken_ms).is_err() {
                taken_ms.clear();
            }
            FileChoice::Selected(strings(&mut env, &uris).into_iter().zip(strings(&mut env, &names)).enumerate()
                .map(|(index, (uri, name))| {
                    let name = crate::services::chosen_file_name(&uri, name, taken_ms.get(index).copied());
                    content_file(uri, name)
                })
                .collect())
        };
        let waiting = HOST.get().and_then(|host| host.take_choice(id));
        crate::services::deliver_choice(waiting, choice, opens != 0, open_files);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeOpened<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    uris: JObjectArray<'local>,
    names: JObjectArray<'local>,
) {
    crate::jni_entry((), || {
        open_files(content_files(&mut env, &uris, &names));
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeLifecycle(
    _: JNIEnv,
    _: JClass,
    activity: jint,
    callback: jint,
) {
    crate::jni_entry((), || {
        if let Some(host) = HOST.get().filter(|host| host.current.admits(activity))
            && let Some(state) = crate::lifecycle::from_activity(callback)
        {
            host.post(ShellEvent::Platform(ctk_runtime::lifecycle::PlatformEvent::Lifecycle(state)));
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeTrimMemory(_: JNIEnv, _: JClass, level: jint) {
    crate::jni_entry((), || {
        if let (Some(host), Some(pressure)) = (HOST.get(), crate::lifecycle::from_trim(level)) {
            host.post(ShellEvent::Platform(ctk_runtime::lifecycle::PlatformEvent::MemoryPressure(pressure)));
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeDisplay<'local>(
    env: JNIEnv<'local>,
    _: JClass<'local>,
    sdk: jint,
    wide_gamut: jboolean,
    hdr_types: jni::objects::JIntArray<'local>,
    ratio_available: jboolean,
    ratio: jfloat,
    highest_ratio: jfloat,
    display_id: jint,
    hosted: jboolean,
    host_display_id: jint,
) {
    crate::jni_entry((), || {
        let length = env.get_array_length(&hdr_types).unwrap_or(0).max(0) as usize;
        let mut types = vec![0; length];
        if env.get_int_array_region(&hdr_types, 0, &mut types).is_err() {
            types.clear();
        }
        crate::display::publish(crate::display::display_color(
            sdk,
            wide_gamut != 0,
            &types,
            ratio_available != 0,
            ratio,
            highest_ratio,
            display_id,
            hosted != 0,
            host_display_id,
        ));
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeBack(_: JNIEnv, _: JClass) {
    crate::jni_entry((), || {
        if let Some(host) = HOST.get() {
            host.post(ShellEvent::Back);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeFocusChanged(
    _: JNIEnv,
    _: JClass,
    activity: jint,
    focused: jboolean,
) {
    crate::jni_entry((), || {
        if let Some(host) = HOST.get().filter(|host| host.current.admits(activity)) {
            host.post(ShellEvent::Focus(focused != JNI_FALSE));
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeBackGesture(
    _: JNIEnv,
    _: JClass,
    phase: jint,
    progress: jfloat,
) {
    crate::jni_entry((), || {
        if let (Some(host), Some(phase)) = (HOST.get(), crate::back_gesture_phase(phase, progress)) {
            host.post(ShellEvent::BackGesture(phase));
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeGalleryChanged(_: JNIEnv, _: JClass) {
    crate::jni_entry((), || {
        if let Some(wake) = GALLERY_WATCH.lock().unwrap().as_ref().cloned() {
            wake();
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeLocalesChanged(_: JNIEnv, _: JClass) {
    crate::jni_entry((), || {
        if let Some(host) = HOST.get() {
            host.post(ShellEvent::Locales);
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeTouchSettings(
    _: JNIEnv,
    _: JClass,
    activity: jint,
    scaled_touch_slop_px: jfloat,
    density: jfloat,
    long_press_ms: jint,
    double_tap_ms: jint,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get().filter(|host| host.current.admits(activity)) else { return };
        let snapshot = crate::services::normalize_touch_settings(
            scaled_touch_slop_px,
            density,
            long_press_ms,
            double_tap_ms,
        );
        host.update_touch_settings(snapshot);
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAppearance(
    _: JNIEnv,
    _: JClass,
    activity: jint,
    ui_mode: jint,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get().filter(|host| host.current.admits(activity)) else { return };
        host.update_dark(crate::services::dark_from_ui_mode(ui_mode));
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeIme<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    kind: jint,
    text: JString<'local>,
    before: jint,
    after: jint,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get() else { return };
        let text = env.get_string(&text).map(String::from).unwrap_or_default();
        if let Some(edit) = crate::ime::connection_edit(kind, text, before, after) {
            host.post(ShellEvent::Ime(edit));
        }
    })
}

fn accessibility() -> Option<Arc<Mutex<AccessibilityState>>> {
    HOST.get()?.accessibility()
}

fn raise(env: &mut JNIEnv, view: &JObject, events: Vec<accesskit_android::QueuedEvents>) {
    for queued in events {
        queued.raise(env, view);
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAccessibilityNode<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    view: JObject<'local>,
    virtual_view_id: jint,
) -> JObject<'local> {
    crate::jni_entry(JObject::null(), || {
        let Some(state) = accessibility() else { return JObject::null() };
        let mut state = state.lock().unwrap();
        state.node_info(&mut env, &view, virtual_view_id)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeKey(
    _: JNIEnv,
    _: JClass,
    key_code: jint,
    unicode: jint,
    meta: jint,
    down: jboolean,
    repeat: jint,
) -> jboolean {
    crate::jni_entry(0, || {
        let Some(host) = HOST.get() else { return 0 };
        match crate::ime::key_event(&mut host.modifier_reports.lock().unwrap(), key_code, unicode as u32, meta, down != 0, repeat) {
            Some(key) => {
                host.post(ShellEvent::Key(key));
                1
            }
            None => 0,
        }
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAccessibilityFocus<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    view: JObject<'local>,
    focus_type: jint,
) -> JObject<'local> {
    crate::jni_entry(JObject::null(), || {
        let Some(state) = accessibility() else { return JObject::null() };
        let mut state = state.lock().unwrap();
        state.find_focus(&mut env, &view, focus_type)
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAccessibilityAction<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    view: JObject<'local>,
    virtual_view_id: jint,
    action: jint,
    arguments: JObject<'local>,
) -> jboolean {
    crate::jni_entry(JNI_FALSE, || {
        let Some(action) = accesskit_android::PlatformAction::from_java(&mut env, action, &arguments) else { return JNI_FALSE };
        let Some(state) = accessibility() else { return JNI_FALSE };
        let Some(events) = state.lock().unwrap().perform(virtual_view_id, &action) else { return JNI_FALSE };
        raise(&mut env, &view, vec![events]);
        JNI_TRUE
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAccessibilityHover<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    view: JObject<'local>,
    action: jint,
    x: jfloat,
    y: jfloat,
) -> jboolean {
    crate::jni_entry(JNI_FALSE, || {
        let Some(state) = accessibility() else { return JNI_FALSE };
        let Some(events) = state.lock().unwrap().hover(action, x, y) else { return JNI_FALSE };
        raise(&mut env, &view, vec![events]);
        JNI_TRUE
    })
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAccessibilityRaise<'local>(
    mut env: JNIEnv<'local>,
    _: JClass<'local>,
    view: JObject<'local>,
) {
    crate::jni_entry((), || {
        let Some(state) = accessibility() else { return };
        let events = state.lock().unwrap().take_events();
        raise(&mut env, &view, events);
    })
}
