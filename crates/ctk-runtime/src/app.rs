use crate::compositor::spawn_compositor_thread;
use crate::pacing::PresentationClock;
use crate::platform::{
    GpuBackendFactory, RuntimePlatform, ShellHandle, ShellLaunchConfig,
};
use crate::router::ContentEventSink;
use crate::state::{
    ActionSink, CompMsg, CompSender, PopupFrameSample, SharedState, ShellCmd, ShellLayout,
    ShellUiSender, UiMsg, WindowFrameSample,
};
use crate::ui::{CtkApp, spawn_ui_thread};
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct CtkAppHost<App: CtkApp> {
    pub shared: Arc<SharedState<App::Snapshot>>,
    pub comp_tx: CompSender,
    pub ui_tx: mpsc::Sender<UiMsg<App::Snapshot, App::Action, App::Query>>,
    pub shell: Arc<dyn ShellHandle>,
    pub initial_scale: f64,
    content_bind_tx: Option<mpsc::Sender<Arc<dyn ContentEventSink>>>,
    gpu_factory: Arc<dyn GpuBackendFactory>,
    ui_thread: Option<JoinHandle<()>>,
    comp_thread: Option<JoinHandle<()>>,
    shell_thread: Option<JoinHandle<()>>,
    closed: bool,
}

impl<App: CtkApp> CtkAppHost<App> {
    #[allow(clippy::too_many_arguments)]
    pub fn launch<E: Send + 'static>(
        config: ShellLaunchConfig,
        app: App,
        gpu_factory: Arc<dyn GpuBackendFactory>,
        ui_clock: Arc<dyn PresentationClock>,
        thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
        platform: Box<dyn RuntimePlatform<E>>,
    ) -> Result<(Self, E), String> {
        let clock = platform.clock();
        let comp_waker = platform.create_loop_waker()?;
        let a11y_factory = platform.accessibility_factory();
        let shared = Arc::new(SharedState::with_clocks(clock, ui_clock));
        shared.layout.store(Arc::new(ShellLayout {
            logical_size: config.initial_size,
            ..Default::default()
        }));

        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp_tx, comp_waker.clone());
        let (ui_tx, ui_rx) = mpsc::channel();
        let shell_ui_tx = ShellUiSender::from_ui_tx(ui_tx.clone());

        let (shell_ready, content_bind_tx, shell_thread) =
            platform.spawn_shell(config, shared.core.clone(), comp_tx.clone(), shell_ui_tx)?;

        let ui_thread = spawn_ui_thread(
            app,
            shared.clone(),
            ui_tx.clone(),
            ui_rx,
            comp_tx.clone(),
            a11y_factory,
        );
        let comp_thread = spawn_compositor_thread::<App>(
            shell_ready.compositor,
            gpu_factory.clone(),
            thread_cpu_ms,
            comp_waker,
            shared.clone(),
            ui_tx.clone(),
            comp_rx,
        );

        let _ = ui_tx.send(UiMsg::BindShell(shell_ready.shell.clone()));

        Ok((
            Self {
                shared,
                comp_tx,
                ui_tx,
                shell: shell_ready.shell,
                initial_scale: shell_ready.initial_scale,
                content_bind_tx: Some(content_bind_tx),
                gpu_factory,
                ui_thread: Some(ui_thread),
                comp_thread: Some(comp_thread),
                shell_thread: Some(shell_thread),
                closed: false,
            },
            shell_ready.embedded,
        ))
    }

    pub fn bind_sinks(
        &mut self,
        action_sink: Arc<dyn ActionSink<App::Action>>,
        content_sink: Arc<dyn ContentEventSink>,
    ) {
        let _ = self.ui_tx.send(UiMsg::BindActionSink(action_sink));
        if let Some(tx) = self.content_bind_tx.take() {
            let _ = tx.send(content_sink);
        }
    }

    pub fn layout(&self) -> Arc<ShellLayout> {
        self.shared.layout.load_full()
    }

    pub fn is_open(&self) -> bool {
        !self.shared.telemetry.closed.load(Ordering::Acquire)
    }

    pub fn maximize(&self) {
        self.shell.send(ShellCmd::Maximize);
    }

    pub fn unmaximize(&self) {
        self.shell.send(ShellCmd::Unmaximize);
    }

    pub fn set_logical_size(&self, size: [u32; 2]) {
        self.shell.send(ShellCmd::SetLogicalSize(size));
    }

    pub fn query_target(&self, name: &str) -> Option<[f32; 4]> {
        let (tx, rx) = mpsc::channel();
        let _ = self.ui_tx.send(UiMsg::QueryTarget(name.to_owned(), tx));
        rx.recv_timeout(Duration::from_secs(5)).ok().flatten()
    }

    pub fn menu_popup_mapped(&self) -> bool {
        self.shared
            .telemetry
            .menu_popup_mapped
            .load(Ordering::Acquire)
    }

    pub fn tooltip_popup_mapped(&self) -> bool {
        self.shared
            .telemetry
            .tooltip_popup_mapped
            .load(Ordering::Acquire)
    }

    pub fn popup_frames(&self) -> Vec<PopupFrameSample> {
        self.shared.telemetry.popup_frames.lock().unwrap().clone()
    }

    pub fn clear_popup_frames(&self) {
        self.shared.telemetry.popup_frames.lock().unwrap().clear();
    }

    pub fn window_frames(&self) -> Vec<WindowFrameSample> {
        self.shared.telemetry.window_frames.lock().unwrap().clone()
    }

    pub fn clear_window_frames(&self) {
        self.shared.telemetry.window_frames.lock().unwrap().clear();
    }

    pub fn action_to_snapshot_ns(&self) -> Vec<u64> {
        self.shared
            .telemetry
            .action_to_snapshot_ns
            .lock()
            .unwrap()
            .clone()
    }

    pub fn clear_action_to_snapshot_ns(&self) {
        self.shared
            .telemetry
            .action_to_snapshot_ns
            .lock()
            .unwrap()
            .clear();
    }

    pub fn observed_pointer(&self) -> Option<[f32; 2]> {
        *self.shared.telemetry.observed_pointer.lock().unwrap()
    }

    pub fn clear_observed_pointer(&self) {
        *self.shared.telemetry.observed_pointer.lock().unwrap() = None;
    }

    pub fn swapchain_reconfigures(&self) -> u64 {
        self.shared
            .telemetry
            .swapchain_reconfigures
            .load(Ordering::Acquire)
    }

    pub fn ui_presents(&self) -> u64 {
        self.shared.telemetry.ui_presents.load(Ordering::Acquire)
    }

    pub fn blocks_canvas(&self, pos: [f32; 2]) -> bool {
        self.shared.hit_regions.load().blocks_canvas(pos)
    }

    pub fn wait_configured(&self, timeout: Duration) -> Result<(), String> {
        let deadline = Instant::now() + timeout;
        while !self.layout().configured || self.ui_presents() == 0 {
            if Instant::now() >= deadline {
                return Err("Timed out waiting for initial window presentation".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        Ok(())
    }

    pub fn signal_shutdown(&self) {
        let _ = self.ui_tx.send(UiMsg::Shutdown);
        let _ = self.comp_tx.send(CompMsg::Shutdown);
    }

    pub fn finish_shutdown(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        self.signal_shutdown();
        if let Some(t) = self.ui_thread.take() {
            let _ = t.join();
        }
        if let Some(t) = self.comp_thread.take() {
            let _ = t.join();
        }
        self.shell.send(ShellCmd::CloseWindow);
        self.shell.stop();
        if let Some(t) = self.shell_thread.take() {
            let _ = t.join();
        }
        self.gpu_factory.on_shutdown();
    }
}

impl<App: CtkApp> Drop for CtkAppHost<App> {
    fn drop(&mut self) {
        self.finish_shutdown();
    }
}
