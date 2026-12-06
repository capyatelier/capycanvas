use crate::motion::MotionEvent;
use jni::objects::{GlobalRef, JClass, JObject, JObjectArray, JValue};
use jni::sys::{jboolean, jfloat, jint};
use jni::{JNIEnv, JavaVM};
use raw_window_handle::{AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex, OnceLock};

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
}

pub(crate) trait Wake: Send + Sync {
    fn wake(&self);
}

#[derive(Default)]
struct Inbox {
    view: ViewState,
    events: Vec<ShellEvent>,
    wake: Option<Arc<dyn Wake>>,
}

pub(crate) struct Host {
    vm: JavaVM,
    shell: GlobalRef,
    windows: [Arc<NativeWindow>; 4],
    inbox: Mutex<Inbox>,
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

    fn post_motion(&self, event: MotionEvent) {
        let mut inbox = self.inbox.lock().unwrap();
        if let Some(wake) = inbox.wake.clone() {
            inbox.events.push(ShellEvent::Motion(event));
            wake.wake();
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
    };
    HOST.set(host).map_err(|_| "The Android shell is already attached".into())
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_art_capycanvas_ctk_CtkShell_nativeAttach<'local>(
    mut env: JNIEnv<'local>,
    class: JClass<'local>,
    surfaces: JObjectArray<'local>,
) {
    if let Err(cause) = attach(&mut env, &class, &surfaces) {
        let _ = env.throw_new("java/lang/IllegalStateException", cause);
    }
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
    let Some(host) = HOST.get() else { return };
    let receipt_ns = ctk_runtime::linux::monotonic_ns();
    if let Some(event) = MotionEvent::from_java(&env, &event, receipt_ns, predicted != 0, prediction_available != 0) {
        host.post_motion(event);
    }
}
