use crate::clock::seconds_to_ns;
use ctk_runtime::platform::ShellExitNotice;
use ctk_runtime::state::{CompMsg, CompSender, FrameTarget, PresentedFrame, RuntimeCore};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::NSObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFRunLoop, CFRunLoopRunResult, kCFRunLoopDefaultMode};
use objc2_foundation::{NSDefaultRunLoopMode, NSRunLoop};
use objc2_quartz_core::CADisplayLink;
use std::sync::{Arc, Mutex};

pub(crate) const FALLBACK_PERIOD_NS: u64 = 16_666_667;

pub type FrameListener = Arc<dyn Fn(FrameTarget) + Send + Sync>;

#[derive(Default)]
pub struct DisplayTiming {
    target: Mutex<Option<FrameTarget>>,
    listener: Mutex<Option<FrameListener>>,
}

impl DisplayTiming {
    pub fn target(&self) -> Option<FrameTarget> {
        *self.target.lock().unwrap()
    }

    pub fn set_listener(&self, listener: FrameListener) {
        *self.listener.lock().unwrap() = Some(listener);
    }

    pub fn period_ns(&self) -> u64 {
        self.target().map_or(FALLBACK_PERIOD_NS, |target| target.period_ns)
    }

    pub fn refresh_hz(&self) -> f64 {
        1_000_000_000.0 / self.period_ns() as f64
    }
}

#[derive(Default)]
struct Requests {
    frame_callback: bool,
    stopped: bool,
}

pub(crate) struct Vsync {
    shared: Arc<RuntimeCore>,
    comp_tx: CompSender,
    requests: Mutex<Requests>,
    exit: Mutex<Option<ShellExitNotice>>,
    pub(crate) timing: Arc<DisplayTiming>,
}

impl Vsync {
    pub(crate) fn new(shared: Arc<RuntimeCore>, comp_tx: CompSender) -> Arc<Self> {
        Arc::new(Self { shared, comp_tx, requests: Mutex::default(), exit: Mutex::default(), timing: Arc::default() })
    }

    pub(crate) fn request_frame_callback(&self) {
        self.requests.lock().unwrap().frame_callback = true;
    }

    pub(crate) fn stop(&self) {
        self.requests.lock().unwrap().stopped = true;
        self.exit.lock().unwrap().take();
    }

    fn running(&self) -> bool {
        !self.requests.lock().unwrap().stopped
    }

    fn tick(&self, link: &CADisplayLink) {
        let period_ns = seconds_to_ns(link.targetTimestamp() - link.timestamp());
        let period_ns = if (1_000_000..=100_000_000).contains(&period_ns) { period_ns } else { FALLBACK_PERIOD_NS };
        let expected_present_ns = seconds_to_ns(link.targetTimestamp());
        self.frame(FrameTarget { expected_present_ns, deadline_ns: expected_present_ns, period_ns });
    }

    pub(crate) fn frame(&self, target: FrameTarget) {
        *self.timing.target.lock().unwrap() = Some(target);
        let listener = self.timing.listener.lock().unwrap().clone();
        if let Some(listener) = listener {
            listener(target);
        }
        self.shared.record_frame_target(target);
        let frame_callback = {
            let mut requests = self.requests.lock().unwrap();
            !requests.stopped && std::mem::take(&mut requests.frame_callback)
        };
        if frame_callback {
            let _ = self.comp_tx.send(CompMsg::FrameCallbackDone);
        }
    }

    pub(crate) fn record_presented(&self, seq: u64, presented_ns: Option<u64>, popup: bool) {
        let Some(presented_ns) = presented_ns else { return };
        let frame = PresentedFrame { seq, presented_ns };
        let (main, popups) = if popup { (None, Some(frame)) } else { (Some(frame), None) };
        self.shared.record_presented(self.timing.period_ns(), main, popups);
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CtkAppleVsyncTarget"]
    #[ivars = Arc<Vsync>]
    pub(crate) struct VsyncTarget;

    impl VsyncTarget {
        #[unsafe(method(tick:))]
        fn tick(&self, link: &CADisplayLink) {
            autoreleasepool(|_| self.ivars().tick(link));
        }
    }
);

impl VsyncTarget {
    pub(crate) fn new(vsync: Arc<Vsync>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(vsync);
        unsafe { msg_send![super(this), init] }
    }
}

pub(crate) struct DetachedLink(pub(crate) Retained<CADisplayLink>);

unsafe impl Send for DetachedLink {}

impl DetachedLink {
    fn into_inner(self) -> Retained<CADisplayLink> {
        self.0
    }
}

pub(crate) fn spawn(vsync: Arc<Vsync>, link: Option<DetachedLink>, exit: ShellExitNotice) -> Result<(), String> {
    let Some(link) = link else {
        *vsync.exit.lock().unwrap() = Some(exit);
        return Ok(());
    };
    std::thread::Builder::new()
        .name("ctk-apple-vsync".into())
        .spawn(move || {
            let _exit = exit;
            let link = link.into_inner();
            unsafe { link.addToRunLoop_forMode(&NSRunLoop::currentRunLoop(), NSDefaultRunLoopMode) };
            while vsync.running() {
                let result = CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, 0.25, false);
                if result == CFRunLoopRunResult::Finished {
                    break;
                }
            }
            link.invalidate();
        })
        .map(drop)
        .map_err(|e| format!("spawn ctk-apple-vsync failed: {e}"))
}
