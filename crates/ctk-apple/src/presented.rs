use crate::pacing::seconds_to_ns;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_metal::MTLDrawable;
use objc2_quartz_core::{CAMetalDrawable, CAMetalLayer};
use std::ptr::NonNull;
use std::sync::{Arc, Mutex};

pub type PresentedSink = Arc<dyn Fn(u64, u64, u64) + Send + Sync>;

#[derive(Default)]
struct DrawableFeedback {
    tag: Option<u64>,
    presented: Option<(u64, u64)>,
}

#[derive(Default)]
pub struct PresentationFeedback {
    latest: Mutex<Option<Arc<Mutex<DrawableFeedback>>>>,
    sink: Mutex<Option<PresentedSink>>,
}

impl PresentationFeedback {
    pub fn set_sink(&self, sink: PresentedSink) {
        *self.sink.lock().unwrap() = Some(sink);
    }

    pub fn tag_latest(&self, tag: u64) -> bool {
        if cfg!(target_abi = "sim") {
            return false;
        }
        let Some(drawable) = self.latest.lock().unwrap().take() else { return false };
        let presented = {
            let mut drawable = drawable.lock().unwrap();
            drawable.tag = Some(tag);
            drawable.presented
        };
        if let Some((presented_ns, observed_ns)) = presented {
            self.deliver(tag, presented_ns, observed_ns);
        }
        true
    }

    fn deliver(&self, tag: u64, presented_ns: u64, observed_ns: u64) {
        let sink = self.sink.lock().unwrap().clone();
        if let Some(sink) = sink {
            sink(tag, presented_ns, observed_ns);
        }
    }

    fn acquired(self: &Arc<Self>, drawable: &ProtocolObject<dyn CAMetalDrawable>) {
        if cfg!(target_abi = "sim") {
            return;
        }
        let slot = Arc::new(Mutex::new(DrawableFeedback::default()));
        *self.latest.lock().unwrap() = Some(Arc::clone(&slot));
        let feedback = Arc::clone(self);
        let handler = RcBlock::new(move |drawable: NonNull<ProtocolObject<dyn MTLDrawable>>| {
            let time = unsafe { drawable.as_ref() }.presentedTime();
            let presented = (if time > 0.0 { seconds_to_ns(time) } else { 0 }, crate::clock::uptime_ns());
            let tag = {
                let mut slot = slot.lock().unwrap();
                slot.presented = Some(presented);
                slot.tag
            };
            if let Some(tag) = tag {
                feedback.deliver(tag, presented.0, presented.1);
            }
        });
        unsafe { drawable.addPresentedHandler(RcBlock::as_ptr(&handler)) };
    }
}

define_class!(
    #[unsafe(super(CAMetalLayer))]
    #[name = "CtkAppleMetalLayer"]
    #[ivars = Arc<PresentationFeedback>]
    pub(crate) struct ObservedMetalLayer;

    impl ObservedMetalLayer {
        #[unsafe(method_id(nextDrawable))]
        fn next_drawable(&self) -> Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> {
            let drawable: Option<Retained<ProtocolObject<dyn CAMetalDrawable>>> = unsafe { msg_send![super(self), nextDrawable] };
            if let Some(drawable) = &drawable {
                self.ivars().acquired(drawable);
            }
            drawable
        }
    }
);

impl ObservedMetalLayer {
    pub(crate) fn new(feedback: Arc<PresentationFeedback>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(feedback);
        unsafe { msg_send![super(this), init] }
    }

    pub(crate) fn feedback(&self) -> Arc<PresentationFeedback> {
        Arc::clone(self.ivars())
    }
}
