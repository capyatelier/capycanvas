use crate::host::Wake;
use crate::pacing::{FrameTimeline, frame_time_target};
use ctk_runtime::pacing::FrameTarget;
use ctk_runtime::state::{CompMsg, CompSender, RuntimeCore};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub(crate) struct Looper(NonNull<ndk_sys::ALooper>);

unsafe impl Send for Looper {}
unsafe impl Sync for Looper {}

impl Looper {
    pub(crate) fn prepare() -> Result<Self, String> {
        let looper = NonNull::new(unsafe { ndk_sys::ALooper_prepare(0) }).ok_or("ALooper_prepare failed")?;
        unsafe { ndk_sys::ALooper_acquire(looper.as_ptr()) };
        Ok(Self(looper))
    }

    pub(crate) fn poll(&self, timeout_ms: i32) {
        unsafe { ndk_sys::ALooper_pollOnce(timeout_ms, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
    }
}

impl Wake for Looper {
    fn wake(&self) {
        unsafe { ndk_sys::ALooper_wake(self.0.as_ptr()) };
    }
}

impl Drop for Looper {
    fn drop(&mut self) {
        unsafe { ndk_sys::ALooper_release(self.0.as_ptr()) };
    }
}

pub(crate) struct FrameRequests {
    looper: Arc<Looper>,
    frame: AtomicBool,
}

impl FrameRequests {
    pub(crate) fn new(looper: Arc<Looper>) -> Self {
        Self { looper, frame: AtomicBool::new(false) }
    }

    pub(crate) fn frame(&self) {
        self.frame.store(true, Ordering::Release);
        self.looper.wake();
    }
}

type VsyncCallback = unsafe extern "C" fn(*const c_void, *mut c_void);
type PostVsyncCallback = unsafe extern "C" fn(*mut ndk_sys::AChoreographer, VsyncCallback, *mut c_void) -> i32;
type PreferredTimeline = unsafe extern "C" fn(*const c_void) -> usize;
type TimelineNanos = unsafe extern "C" fn(*const c_void, usize) -> i64;

struct FrameTimelineApi {
    post_vsync_callback: PostVsyncCallback,
    preferred_index: PreferredTimeline,
    expected_present: TimelineNanos,
    deadline: TimelineNanos,
}

impl FrameTimelineApi {
    fn get() -> Option<&'static Self> {
        static API: OnceLock<Option<FrameTimelineApi>> = OnceLock::new();
        API.get_or_init(|| unsafe {
            let symbol = |name: &std::ffi::CStr| NonNull::new(libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()));
            Some(Self {
                post_vsync_callback: std::mem::transmute::<NonNull<c_void>, PostVsyncCallback>(symbol(c"AChoreographer_postVsyncCallback")?),
                preferred_index: std::mem::transmute::<NonNull<c_void>, PreferredTimeline>(symbol(c"AChoreographerFrameCallbackData_getPreferredFrameTimelineIndex")?),
                expected_present: std::mem::transmute::<NonNull<c_void>, TimelineNanos>(symbol(c"AChoreographerFrameCallbackData_getFrameTimelineExpectedPresentationTimeNanos")?),
                deadline: std::mem::transmute::<NonNull<c_void>, TimelineNanos>(symbol(c"AChoreographerFrameCallbackData_getFrameTimelineDeadlineNanos")?),
            })
        })
        .as_ref()
    }

    fn target(&self, data: *const c_void, period_ns: u64) -> FrameTarget {
        let index = unsafe { (self.preferred_index)(data) };
        FrameTarget {
            expected_present_ns: unsafe { (self.expected_present)(data, index) }.max(0) as u64,
            deadline_ns: unsafe { (self.deadline)(data, index) }.max(0) as u64,
            period_ns,
        }
    }
}

pub(crate) struct FrameClock {
    choreographer: NonNull<ndk_sys::AChoreographer>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    requests: Arc<FrameRequests>,
    timeline: Arc<FrameTimeline>,
    posted: AtomicBool,
}

impl FrameClock {
    pub(crate) fn new(
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        requests: Arc<FrameRequests>,
        timeline: Arc<FrameTimeline>,
        refresh_hz: f32,
    ) -> Result<Box<Self>, String> {
        let choreographer = NonNull::new(unsafe { ndk_sys::AChoreographer_getInstance() }).ok_or("AChoreographer is unavailable")?;
        if refresh_hz > 0.0 {
            timeline.set_period((1e9 / f64::from(refresh_hz)) as i64);
        }
        let clock = Box::new(Self { choreographer, shared, comp_tx, requests, timeline, posted: AtomicBool::new(false) });
        unsafe {
            ndk_sys::AChoreographer_registerRefreshRateCallback(choreographer.as_ptr(), Some(on_refresh_rate), clock.data());
        }
        clock.post();
        Ok(clock)
    }

    fn data(&self) -> *mut c_void {
        (self as *const Self).cast_mut().cast()
    }

    fn post(&self) {
        if self.posted.swap(true, Ordering::AcqRel) {
            return;
        }
        match FrameTimelineApi::get() {
            Some(api) => unsafe { (api.post_vsync_callback)(self.choreographer.as_ptr(), on_vsync, self.data()); },
            None => unsafe { ndk_sys::AChoreographer_postFrameCallback64(self.choreographer.as_ptr(), Some(on_frame), self.data()); },
        }
    }

    pub(crate) fn service(&self, visible: bool) {
        if visible && self.requests.frame.load(Ordering::Acquire) {
            self.post();
        }
    }

    fn on_target(&self, target: FrameTarget) {
        self.posted.store(false, Ordering::Release);
        self.timeline.observe(target);
        self.shared.record_frame_target(target);
        if self.requests.frame.swap(false, Ordering::AcqRel) {
            let _ = self.comp_tx.send(CompMsg::FrameCallbackDone);
        }
    }
}

impl Drop for FrameClock {
    fn drop(&mut self) {
        unsafe {
            ndk_sys::AChoreographer_unregisterRefreshRateCallback(self.choreographer.as_ptr(), Some(on_refresh_rate), self.data());
        }
    }
}

unsafe extern "C" fn on_vsync(data: *const c_void, clock: *mut c_void) {
    let clock = unsafe { &*clock.cast::<FrameClock>() };
    let Some(api) = FrameTimelineApi::get() else { return };
    clock.on_target(api.target(data, clock.timeline.period_ns()));
}

unsafe extern "C" fn on_frame(frame_time_ns: i64, data: *mut c_void) {
    let clock = unsafe { &*data.cast::<FrameClock>() };
    clock.on_target(frame_time_target(frame_time_ns, clock.timeline.period_ns()));
}

unsafe extern "C" fn on_refresh_rate(period_ns: i64, data: *mut c_void) {
    let clock = unsafe { &*data.cast::<FrameClock>() };
    if clock.timeline.set_period(period_ns) {
        clock.post();
    }
}
