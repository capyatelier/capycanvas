use crate::host::Wake;
use ctk_runtime::state::{CompMsg, CompSender, PopupSlot, RuntimeCore};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const DEFAULT_PERIOD_NS: u64 = 16_666_667;

pub struct VsyncTimeline {
    vsync_ns: AtomicU64,
    period_ns: AtomicU64,
}

impl Default for VsyncTimeline {
    fn default() -> Self {
        Self { vsync_ns: AtomicU64::new(0), period_ns: AtomicU64::new(DEFAULT_PERIOD_NS) }
    }
}

impl VsyncTimeline {
    pub fn period_ns(&self) -> u64 {
        self.period_ns.load(Ordering::Acquire)
    }

    pub fn latest_vsync_ns(&self, now_ns: u64) -> u64 {
        let vsync = self.vsync_ns.load(Ordering::Acquire);
        let period = self.period_ns().max(1);
        if vsync == 0 || vsync > now_ns {
            return vsync.min(now_ns);
        }
        vsync + (now_ns - vsync) / period * period
    }

    fn set_period(&self, period_ns: u64) {
        if (1_000_000..=1_000_000_000).contains(&period_ns) {
            self.period_ns.store(period_ns, Ordering::Release);
        }
    }

    fn observe(&self, vsync_ns: u64) {
        self.vsync_ns.store(vsync_ns, Ordering::Release);
    }
}

pub(crate) struct Looper(NonNull<ndk_sys::ALooper>);

unsafe impl Send for Looper {}
unsafe impl Sync for Looper {}

impl Looper {
    pub(crate) fn prepare() -> Result<Self, String> {
        let looper = NonNull::new(unsafe { ndk_sys::ALooper_prepare(0) }).ok_or("ALooper_prepare failed")?;
        unsafe { ndk_sys::ALooper_acquire(looper.as_ptr()) };
        Ok(Self(looper))
    }

    pub(crate) fn poll(&self) {
        unsafe { ndk_sys::ALooper_pollOnce(-1, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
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

#[derive(Default)]
struct Requests {
    frame: bool,
    main: Vec<u64>,
    popups: Vec<u64>,
}

pub(crate) struct FrameRequests {
    looper: Arc<Looper>,
    pending: Mutex<Requests>,
}

impl FrameRequests {
    pub(crate) fn new(looper: Arc<Looper>) -> Self {
        Self { looper, pending: Mutex::default() }
    }

    pub(crate) fn frame(&self) {
        self.pending.lock().unwrap().frame = true;
        self.looper.wake();
    }

    pub(crate) fn presentation(&self, slot: Option<PopupSlot>, seq: u64) {
        let mut pending = self.pending.lock().unwrap();
        match slot {
            None => pending.main.push(seq),
            Some(_) => pending.popups.push(seq),
        }
        drop(pending);
        self.looper.wake();
    }

    fn wanted(&self) -> bool {
        let pending = self.pending.lock().unwrap();
        pending.frame || !pending.main.is_empty() || !pending.popups.is_empty()
    }
}

pub(crate) struct FrameClock {
    choreographer: NonNull<ndk_sys::AChoreographer>,
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    requests: Arc<FrameRequests>,
    timeline: Arc<VsyncTimeline>,
    posted: AtomicBool,
}

impl FrameClock {
    pub(crate) fn new(
        shared: Arc<RuntimeCore>,
        comp_tx: CompSender,
        requests: Arc<FrameRequests>,
        timeline: Arc<VsyncTimeline>,
        refresh_hz: f32,
    ) -> Result<Box<Self>, String> {
        let choreographer = NonNull::new(unsafe { ndk_sys::AChoreographer_getInstance() }).ok_or("AChoreographer is unavailable")?;
        if refresh_hz > 0.0 {
            timeline.set_period((1e9 / f64::from(refresh_hz)) as u64);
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
        if !self.posted.swap(true, Ordering::AcqRel) {
            unsafe { ndk_sys::AChoreographer_postFrameCallback64(self.choreographer.as_ptr(), Some(on_frame), self.data()) };
        }
    }

    pub(crate) fn service(&self, visible: bool) {
        if visible && self.requests.wanted() {
            self.post();
        }
    }

    fn on_frame(&self, frame_time_ns: u64) {
        self.posted.store(false, Ordering::Release);
        self.timeline.observe(frame_time_ns);
        let requests = std::mem::take(&mut *self.requests.pending.lock().unwrap());
        let presented = |seq| ctk_runtime::state::PresentedFrame { seq, presented_ns: frame_time_ns };
        self.shared.record_vblank(frame_time_ns, self.timeline.period_ns());
        self.shared.record_presented(self.timeline.period_ns(), requests.main.into_iter().map(presented), requests.popups.into_iter().map(presented));
        if requests.frame {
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

unsafe extern "C" fn on_frame(frame_time_ns: i64, data: *mut c_void) {
    let clock = unsafe { &*data.cast::<FrameClock>() };
    clock.on_frame(frame_time_ns.max(0) as u64);
}

unsafe extern "C" fn on_refresh_rate(period_ns: i64, data: *mut c_void) {
    let clock = unsafe { &*data.cast::<FrameClock>() };
    clock.timeline.set_period(period_ns.max(0) as u64);
}
