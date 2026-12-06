use crate::{WebGpu, WebPlatform};
use ctk_runtime::app::CtkAppHost;
use ctk_runtime::pacing::NullPresentationClock;
use ctk_runtime::platform::ShellLaunchConfig;
use ctk_runtime::state::ActionSink;
use ctk_runtime::ui::CtkApp;
use std::sync::Arc;

struct LocalActions;

impl ActionSink<()> for LocalActions {
    fn send_action(&self, _action: ()) {}
    fn on_request_close(&self) {}
}

pub fn report_panics() {
    std::panic::set_hook(Box::new(|info| web_sys::console::error_1(&info.to_string().into())));
    ctk_loop::set_error_sink(|text| web_sys::console::error_1(&text.into()));
}

#[expect(clippy::arc_with_non_send_sync, reason = "The browser runs the app, its loops and its GPU on one thread")]
pub fn launch<App: CtkApp<Action = ()>>(parent_id: &str, title: &str, app: App, gpu: WebGpu) -> Result<CtkAppHost<App>, String> {
    report_panics();
    let config = ShellLaunchConfig { app_id: title.into(), title: title.into(), initial_size: [800, 600], min_size: [1, 1] };
    let (host, _) = CtkAppHost::launch(
        config,
        app,
        Arc::new(LocalActions),
        Arc::new(gpu),
        Arc::new(NullPresentationClock),
        Arc::new(|| 0.0),
        Box::new(WebPlatform::new(parent_id)),
    )?;
    Ok(host)
}

