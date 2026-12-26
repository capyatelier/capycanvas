#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

mod a11y;
#[cfg(any(test, target_arch = "wasm32"))]
mod back_history;
#[cfg(any(test, target_arch = "wasm32"))]
mod browser;
#[cfg(target_arch = "wasm32")]
mod clock;
#[cfg(target_arch = "wasm32")]
mod files;
#[cfg(any(test, target_arch = "wasm32"))]
mod formats;
#[cfg(target_arch = "wasm32")]
mod gpu;
#[cfg(target_arch = "wasm32")]
mod host;
mod ime;
#[cfg(any(test, target_arch = "wasm32"))]
mod languages;
#[cfg(target_arch = "wasm32")]
mod launch;
#[cfg(any(test, target_arch = "wasm32"))]
mod layout;
#[cfg(any(test, target_arch = "wasm32"))]
mod media_preferences;
#[cfg(any(test, target_arch = "wasm32"))]
mod pointer;
#[cfg(target_arch = "wasm32")]
mod services;
#[cfg(target_arch = "wasm32")]
mod shell;
#[cfg(any(test, target_arch = "wasm32"))]
mod surface_policy;
#[cfg(any(test, target_arch = "wasm32"))]
mod wheel_pinch;
#[cfg(target_arch = "wasm32")]
mod workers;

#[cfg(target_arch = "wasm32")]
pub use browser::{KeyboardPlatform, browser_keyboard_platform};
#[cfg(target_arch = "wasm32")]
pub use clock::{WebClock, event_ns, now_ns};
#[cfg(target_arch = "wasm32")]
pub use files::{blob_file, configure_dir_handle_transport, on_launch_files, web_file};
#[cfg(target_arch = "wasm32")]
pub use gpu::WebGpu;
#[cfg(target_arch = "wasm32")]
pub use host::{FrameLoopHost, first_presented, wake};
#[cfg(target_arch = "wasm32")]
pub use services::WebServices;
#[cfg(target_arch = "wasm32")]
pub use shell::{WebEmbedded, WebPlatform};
#[cfg(target_arch = "wasm32")]
pub use launch::{launch, report_panics};
#[cfg(target_arch = "wasm32")]
pub use workers::{
    TransferCall, TransferWorkerLane, WorkerTransferJob, ctk_run_worker_file_job,
    ctk_run_worker_job, ctk_run_worker_transfer_job, set_glue_url, transfer_worker_lane,
};

#[cfg(test)]
mod tests {
    use ctk_loop::{FrameScheduler, Handled, LoopBody};
    use ctk_runtime::platform::{COMPOSITOR_STAGE, CONTENT_STAGE, MODEL_STAGE, UI_STAGE};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    type Renders = Arc<Mutex<Vec<(&'static str, u64)>>>;

    struct Timed {
        name: &'static str,
        cost_ns: u64,
        clock: Arc<AtomicU64>,
        renders: Renders,
    }

    impl LoopBody for Timed {
        fn handle(&mut self) -> Handled {
            Handled::Idle
        }

        fn render(&mut self) -> Option<u64> {
            self.renders.lock().unwrap().push((self.name, self.clock.load(Ordering::Relaxed)));
            self.clock.fetch_add(self.cost_ns, Ordering::Relaxed);
            None
        }
    }

    #[test]
    fn a_slow_ui_render_never_delays_the_stroke_frame_in_a_web_frame_turn() {
        let scheduler = FrameScheduler::new(Arc::new(|| {}));
        let (clock, renders) = (Arc::new(AtomicU64::new(0)), Renders::default());
        for (stage, name, cost_ns) in [(UI_STAGE, "ui", 30_000_000), (COMPOSITOR_STAGE, "compositor", 1_000_000), (CONTENT_STAGE, "stroke", 2_000_000), (MODEL_STAGE, "owner", 1_000_000)] {
            let (id, _) = scheduler.register(stage);
            let (clock, renders) = (clock.clone(), renders.clone());
            scheduler.start(id, Box::new(move || Some(Box::new(Timed { name, cost_ns, clock, renders }) as Box<dyn LoopBody>)));
        }
        scheduler.frame(0);
        assert_eq!(*renders.lock().unwrap(), [("owner", 0), ("stroke", 1_000_000), ("ui", 3_000_000), ("compositor", 33_000_000)]);
    }
}
