use crate::compositor::start_compositor_loop;
use crate::pacing::PresentationClock;
use crate::platform::{
    COMPOSITOR_STAGE, FormFactor, GpuBackendFactory, LoopHost, RuntimePlatform, ShellHandle, ShellJoin, ShellLaunchConfig, Teardown, UI_STAGE,
};
use crate::router::ContentEventSink;
use crate::services::PlatformServices;
use crate::state::{
    ActionSink, CompMsg, CompSender, PopupFrameSample, SharedState, ShellCmd, ShellLayout,
    ShellUiSender, UiMsg, UiSender, WindowFrameSample,
};
use crate::ui::{CtkApp, start_ui_loop};
use ctk_scene::CursorIcon;
use std::sync::atomic::Ordering;
use std::sync::{Arc, mpsc};
use std::time::Duration;

pub struct CtkAppHost<App: CtkApp> {
    pub shared: Arc<SharedState<App::Snapshot>>,
    pub comp_tx: CompSender,
    pub ui_tx: UiSender<App::Snapshot, App::Query>,
    pub shell: Arc<dyn ShellHandle>,
    pub services: Arc<dyn PlatformServices>,
    pub loop_host: Arc<dyn LoopHost>,
    pub initial_scale: f64,
    pub form_factor: FormFactor,
    content_bind_tx: Option<mpsc::Sender<Arc<dyn ContentEventSink>>>,
    gpu_factory: Arc<dyn GpuBackendFactory>,
    ui_thread: Option<Box<dyn ShellJoin>>,
    comp_thread: Option<Box<dyn ShellJoin>>,
    shell_join: Option<Box<dyn ShellJoin>>,
    closed: bool,
}

impl<App: CtkApp> CtkAppHost<App> {
    #[allow(clippy::too_many_arguments)]
    pub fn launch<E: Send + 'static>(
        config: ShellLaunchConfig,
        app: App,
        action_sink: Arc<dyn ActionSink<App::Action>>,
        gpu_factory: Arc<dyn GpuBackendFactory>,
        ui_clock: Arc<dyn PresentationClock>,
        thread_cpu_ms: Arc<dyn Fn() -> f64 + Send + Sync>,
        platform: Box<dyn RuntimePlatform<E>>,
    ) -> Result<(Self, E), String> {
        let fonts = ctk::style::text_measure::init_shared_fonts(platform.shared_fonts());
        if let Some(face) = app.ui_font() {
            face.install_as_sans(fonts);
        }
        let loop_host = platform.loop_host();
        let ui_slot = loop_host.register(UI_STAGE, "ctk-ui")?;
        let comp_slot = loop_host.register(COMPOSITOR_STAGE, "ctk-comp")?;
        let a11y_factory = platform.accessibility_factory();
        let shared = Arc::new(SharedState::with_clocks(loop_host.clock(), ui_clock));
        shared.canvas_geometry.set_compositor_waker(comp_slot.waker.clone());
        shared.shell.layout.store(Arc::new(ShellLayout {
            size: crate::state::SurfaceSize::Logical(config.initial_size),
            ..Default::default()
        }));

        let (raw_comp_tx, comp_rx) = mpsc::channel();
        let comp_tx = CompSender::new(raw_comp_tx, comp_slot.waker.clone());
        let (ui_tx, ui_rx) = crate::state::channel(ui_slot.waker.clone());
        let shell_ui_tx = ShellUiSender::from_ui_tx(ui_tx.clone());

        let pipeline_compiler = platform.pipeline_compiler();
        let (shell_ready, content_bind_tx, shell_join) =
            platform.spawn_shell(config, shared.core.clone(), comp_tx.clone(), shell_ui_tx)?;

        let ui_thread = start_ui_loop(
            ui_slot,
            app,
            shared.clone(),
            ui_tx.clone(),
            ui_rx,
            comp_tx.clone(),
            a11y_factory,
            action_sink,
            shell_ready.shell.clone(),
            shell_ready.services.clone(),
        )?;
        let comp_thread = start_compositor_loop::<App>(
            comp_slot,
            loop_host.job_lane("ui-shader-prewarm").ok(),
            pipeline_compiler,
            shell_ready.compositor,
            gpu_factory.clone(),
            thread_cpu_ms,
            shared.clone(),
            ui_tx.clone(),
            comp_rx,
        )?;

        Ok((
            Self {
                shared,
                comp_tx,
                ui_tx,
                shell: shell_ready.shell,
                services: shell_ready.services,
                loop_host,
                initial_scale: shell_ready.initial_scale,
                form_factor: shell_ready.form_factor,
                content_bind_tx: Some(content_bind_tx),
                gpu_factory,
                ui_thread: Some(ui_thread),
                comp_thread: Some(comp_thread),
                shell_join: Some(shell_join),
                closed: false,
            },
            shell_ready.embedded,
        ))
    }

    pub fn bind_content_sink(&mut self, content_sink: Arc<dyn ContentEventSink>) {
        if let Some(tx) = self.content_bind_tx.take() {
            let _ = tx.send(content_sink);
        }
    }

    pub fn layout(&self) -> Arc<ShellLayout> {
        self.shared.shell.layout.load_full()
    }

    pub fn is_open(&self) -> bool {
        !self.shared.telemetry.closed.is_closed()
    }

    pub fn wait_closed(&self) {
        self.shared.telemetry.closed.wait();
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
        self.shared.telemetry.ui_presents.get()
    }

    pub fn sync_compositor(&self, timeout: std::time::Duration) -> bool {
        let (reply, done) = mpsc::channel();
        self.comp_tx.send(CompMsg::Barrier(reply)).is_ok() && done.recv_timeout(timeout).is_ok()
    }

    pub fn ui_settled(&self) -> bool {
        let telemetry = &self.shared.telemetry;
        let built = telemetry.built_scene_seq.load(Ordering::Acquire);
        built != 0 && telemetry.settled_scene_seq.load(Ordering::Acquire) == built
            && telemetry.host_textures.lock().unwrap().as_ref().is_none_or(|source| {
                let synced = telemetry.synced_host_textures.lock().unwrap();
                source.latest().iter().all(|texture| synced.get(&texture.id) == Some(&texture.revision))
            })
    }

    pub fn hits_ui(&self, pos: [f32; 2]) -> bool {
        self.hits_ui_for(pos, false)
    }

    pub fn hits_ui_for(&self, pos: [f32; 2], is_touch: bool) -> bool {
        self.shared.ui.presented_hits.load().regions.opaque_at_for(pos, is_touch)
    }

    pub fn cursor(&self) -> CursorIcon {
        *self.shared.telemetry.current_cursor.lock().unwrap()
    }

    pub fn wait_configured(&self, timeout: Duration) -> Result<(), String> {
        if self.shared.telemetry.ui_presents.wait_first(timeout) && self.layout().configured {
            Ok(())
        } else {
            Err(self.startup_failure().unwrap_or_else(|| "Timed out waiting for initial window presentation".into()))
        }
    }

    pub fn startup_failure(&self) -> Option<String> {
        self.shared.telemetry.ui_presents.startup_failure()
    }

    pub fn teardown(&mut self) -> Teardown {
        if std::mem::replace(&mut self.closed, true) {
            return Teardown::default();
        }
        let (ui_tx, comp_tx, shell, gpu) = (self.ui_tx.clone(), self.comp_tx.clone(), self.shell.clone(), self.gpu_factory.clone());
        Teardown::default()
            .then(move || {
                let _ = ui_tx.send(UiMsg::Shutdown);
                let _ = comp_tx.send(CompMsg::Shutdown);
            })
            .after(self.ui_thread.take())
            .after(self.comp_thread.take())
            .then(move || {
                shell.send(ShellCmd::CloseWindow);
                shell.stop();
            })
            .after(self.shell_join.take())
            .then(move || gpu.on_shutdown())
    }

    pub fn finish_shutdown(&mut self) {
        let (finished, waiting) = self.loop_host.exit_signal();
        self.teardown().start(finished);
        waiting.join();
    }
}

impl<App: CtkApp> Drop for CtkAppHost<App> {
    fn drop(&mut self) {
        self.finish_shutdown();
    }
}
