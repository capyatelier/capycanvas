use crate::a11y::AccessibilityState;
use crate::drag;
use crate::ime::EditorState;
use crate::motion::MotionEvent;
use ctk_runtime::services::{DragSession, DropPhase, FileHandle, PlatformFile, ReadSeek};
use jni::objects::{GlobalRef, JClass, JObject, JObjectArray, JString, JValue};
use jni::sys::{JNI_FALSE, JNI_TRUE, jboolean, jfloat, jint};
use jni::{JNIEnv, JavaVM};
use raw_window_handle::{AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock, Weak};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Layer {
    Canvas,
    Ui,
    Menu,
    Tooltip,
}

impl Layer {
    const ALL: [Self; 4] = [Self::Canvas, Self::Ui, Self::Menu, Self::Tooltip];

    fn index(self) -> usize {
        self as usize
    }
}

pub struct NativeWindow(NonNull<ndk_sys::ANativeWindow>);

unsafe impl Send for NativeWindow {}
unsafe impl Sync for NativeWindow {}

impl NativeWindow {
    pub fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Android(AndroidDisplayHandle::new())),
            raw_window_handle: RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(self.0.cast())),
        }
    }
}

impl Drop for NativeWindow {
    fn drop(&mut self) {
        unsafe { ndk_sys::ANativeWindow_release(self.0.as_ptr()) };
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct ViewState {
    pub(crate) physical: [u32; 2],
    pub(crate) density: f32,
    pub(crate) smallest_display_dp: f32,
    pub(crate) refresh_hz: f32,
    pub(crate) visible: bool,
    pub(crate) buffer_quarter_turns: u32,
}

pub(crate) enum ShellEvent {
    View,
    Motion(MotionEvent),
    Drop { drag: DragSession, phase: DropPhase, physical: [f32; 2], files: Option<Vec<FileHandle>> },
    Ime(ctk_runtime::ime::ImeEdit),
    Key(ctk::KeyEvent),
}

pub(crate) trait Wake: Send + Sync {
    fn wake(&self);
}

#[derive(Default)]
struct Inbox {
    view: ViewState,
    drag: DragSession,
    events: Vec<ShellEvent>,
    wake: Option<Arc<dyn Wake>>,
}

pub(crate) struct Host {
    vm: JavaVM,
    shell: GlobalRef,
    windows: [Arc<NativeWindow>; 4],
    inbox: Mutex<Inbox>,
    accessibility: Mutex<Weak<Mutex<AccessibilityState>>>,
}

static HOST: OnceLock<Host> = OnceLock::new();

pub(crate) fn host() -> Result<&'static Host, String> {
    HOST.get().ok_or_else(|| "The Android shell has no surfaces yet".into())
}

impl Host {
    pub(crate) fn window(&self, layer: Layer) -> Arc<NativeWindow> {
        Arc::clone(&self.windows[layer.index()])
    }

    pub(crate) fn view(&self) -> ViewState {
        self.inbox.lock().unwrap().view
    }

    pub(crate) fn connect(&self, wake: Arc<dyn Wake>) -> ViewState {
        let mut inbox = self.inbox.lock().unwrap();
        inbox.wake = Some(wake);
        inbox.events.clear();
        inbox.view
    }

    pub(crate) fn disconnect(&self) {
        let mut inbox = self.inbox.lock().unwrap();
        inbox.wake = None;
        inbox.events.clear();
    }

    pub(crate) fn take_events(&self) -> Vec<ShellEvent> {
        std::mem::take(&mut self.inbox.lock().unwrap().events)
    }

    fn update_view(&self, update: impl FnOnce(&mut ViewState)) {
        let mut inbox = self.inbox.lock().unwrap();
        update(&mut inbox.view);
        if let Some(wake) = inbox.wake.clone() {
            inbox.events.push(ShellEvent::View);
            wake.wake();
        }
    }

    fn post(&self, event: ShellEvent) {
        let mut inbox = self.inbox.lock().unwrap();
        if let Some(wake) = inbox.wake.clone() {
            inbox.events.push(event);
            wake.wake();
        }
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

    fn open_content(&self, uri: &str, mode: &str) -> std::io::Result<std::fs::File> {
        let failed = |error: jni::errors::Error| std::io::Error::other(error.to_string());
        let mut env = self.vm.attach_current_thread_permanently().map_err(failed)?;
        let (uri, mode) = (env.new_string(uri).map_err(failed)?, env.new_string(mode).map_err(failed)?);
        let class: &JClass = self.shell.as_obj().into();
        let opened = env.call_static_method(class, "openContent", "(Ljava/lang/String;Ljava/lang/String;)I",
            &[JValue::Object(&uri), JValue::Object(&mode)]).and_then(|fd| fd.i());
        if opened.is_err() {
            let _ = env.exception_clear();
        }
        match opened.map_err(failed)? {
            fd if fd >= 0 => Ok(unsafe { std::os::fd::FromRawFd::from_raw_fd(fd) }),
            _ => Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "The dropped file can no longer be read")),
        }
    }

    pub(crate) fn place(&self, layer: Layer, origin: [i32; 2], size: [u32; 2], visible: bool) {
        self.call_static("placeLayer", "(IIIIIZ)V", &[
            JValue::Int(layer.index() as jint),
            JValue::Int(origin[0]),
            JValue::Int(origin[1]),
            JValue::Int(size[0].max(1) as jint),
            JValue::Int(size[1].max(1) as jint),
            JValue::Bool(visible.into()),
        ]);
    }

    pub(crate) fn languages(&self) -> Vec<String> {
        let Ok(mut env) = self.vm.attach_current_thread_permanently() else { return Vec::new() };
        let tags = env.call_static_method("android/os/LocaleList", "getDefault", "()Landroid/os/LocaleList;", &[])
            .and_then(|list| list.l())
            .and_then(|list| env.call_method(&list, "toLanguageTags", "()Ljava/lang/String;", &[]))
            .and_then(|tags| tags.l())
            .and_then(|tags| env.get_string(&JString::from(tags)).map(String::from));
        match tags {
            Ok(tags) => crate::locale_tags(&tags),
            Err(_) => {
                let _ = env.exception_clear();
                Vec::new()
            }
        }
    }

    pub(crate) fn set_text_input(&self, editor: &EditorState) {
        let Ok(env) = self.vm.attach_current_thread_permanently() else { return };
        let Ok(text) = env.new_string(&editor.text) else {
            let _ = env.exception_clear();
            return;
        };
        self.call_static("setTextInput", "(ZIILjava/lang/String;IIII)V", &[
            JValue::Bool(editor.enabled.into()),
            JValue::Int(editor.input_type),
            JValue::Int(editor.ime_options),
            JValue::Object(&text),
            JValue::Int(editor.selection[0]),
            JValue::Int(editor.selection[1]),
            JValue::Int(editor.composing[0]),
            JValue::Int(editor.composing[1]),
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

    fn call_static(&self, name: &str, signature: &str, args: &[JValue]) {
        let Ok(mut env) = self.vm.attach_current_thread_permanently() else { return };
        let class: &JClass = self.shell.as_obj().into();
        if env.call_static_method(class, name, signature, args).is_err() {
            let _ = env.exception_describe();
            let _ = env.exception_clear();
        }
    }
}

fn attach(env: &mut JNIEnv, class: &JClass, surfaces: &JObjectArray) -> Result<(), String> {
    let error = |error: jni::errors::Error| error.to_string();
    let mut windows = Vec::with_capacity(Layer::ALL.len());
    for layer in Layer::ALL {
        let surface = env.get_object_array_element(surfaces, layer.index() as jint).map_err(error)?;
        let window = unsafe { ndk_sys::ANativeWindow_fromSurface(env.get_native_interface().cast(), surface.as_raw().cast()) };
        windows.push(Arc::new(NativeWindow(NonNull::new(window).ok_or("Android did not provide a layer surface")?)));
    }
    let host = Host {
        vm: env.get_java_vm().map_err(error)?,
        shell: env.new_global_ref(class).map_err(error)?,
        windows: windows.try_into().map_err(|_| "Android provided the wrong number of layers")?,
        inbox: Mutex::default(),
        accessibility: Mutex::default(),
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
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeConfigure(
    _: JNIEnv,
    _: JClass,
    width: jint,
    height: jint,
    density: jfloat,
    smallest_display_dp: jfloat,
    refresh_hz: jfloat,
    visible: jboolean,
    transform_hint: jint,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get() else { return };
        host.update_view(|view| {
            if width > 0 && height > 0 {
                view.physical = [width as u32, height as u32];
            }
            view.density = density;
            view.smallest_display_dp = smallest_display_dp;
            view.refresh_hz = refresh_hz;
            view.visible = visible != 0;
            view.buffer_quarter_turns = buffer_quarter_turns(transform_hint);
        });
    })
}

fn buffer_quarter_turns(transform_hint: jint) -> u32 {
    const ROTATE_90: jint = 4;
    const ROTATE_180: jint = 3;
    const ROTATE_270: jint = 7;
    match transform_hint {
        ROTATE_90 => 1,
        ROTATE_180 => 2,
        ROTATE_270 => 3,
        _ => 0,
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeMotion<'local>(
    env: JNIEnv<'local>,
    _: JClass<'local>,
    event: JObject<'local>,
    predicted: jboolean,
    prediction_available: jboolean,
) {
    crate::jni_entry((), || {
        let Some(host) = HOST.get() else { return };
        let receipt_ns = ctk_runtime::linux::monotonic_ns();
        if let Some(event) = MotionEvent::from_java(&env, &event, receipt_ns, predicted != 0, prediction_available != 0) {
            host.post(ShellEvent::Motion(event));
        }
    })
}

struct ContentFile {
    uri: String,
    name: String,
}

impl PlatformFile for ContentFile {
    fn name(&self) -> &str { &self.name }
    fn uri(&self) -> &str { &self.uri }
    fn local_path(&self) -> Option<&std::path::Path> { None }
    fn read(&self) -> std::io::Result<Box<dyn ReadSeek>> { Ok(Box::new(host().map_err(std::io::Error::other)?.open_content(&self.uri, "r")?)) }
    fn write(&self) -> std::io::Result<Box<dyn std::io::Write + Send>> {
        Ok(Box::new(host().map_err(std::io::Error::other)?.open_content(&self.uri, "rwt")?))
    }
}

fn strings(env: &mut JNIEnv, array: &JObjectArray) -> Vec<String> {
    let length = env.get_array_length(array).unwrap_or(0);
    (0..length).filter_map(|index| {
        let item = JString::from(env.get_object_array_element(array, index).ok()?);
        env.get_string(&item).ok().map(String::from)
    }).collect()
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
        let files = strings(&mut env, &uris).into_iter().zip(strings(&mut env, &names))
            .map(|(uri, name)| FileHandle::new(ContentFile { uri, name })).collect();
        host.dropped([x, y], files);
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
        match crate::ime::key_event(key_code, unicode as u32, meta, down != 0, repeat) {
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
