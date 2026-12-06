use std::time::Duration;

use ctk_wayland::{Claim, SingleInstance};

fn main() {
    layer_linux_common::storage::open_installed_app_folders();
    let Some(launch) = layer_ui_owner::launch_args(std::env::args().skip(1)) else { std::process::exit(1) };
    let files = launch.files;
    let opens = layer_ui_owner::ForwardedOpens::default();
    let forward = opens.clone();
    let bus_name = format!("{}.Gpu", layer_linux_common::storage::APP_ID);
    let instance = match SingleInstance::claim(&bus_name, &files, Box::new(move |files| forward.open(files))) {
        Ok(Claim::Forwarded) => return,
        Ok(Claim::Primary(instance)) => Some(instance),
        Err(err) => {
            eprintln!("Files opened from other launches will start another window: {err}");
            None
        }
    };
    let app = match layer_linux_gpu::launch_app(layer_linux_common::storage::APP_ID, launch.window_size.unwrap_or([1200, 900])) {
        Ok(app) => app,
        Err(err) => {
            eprintln!("Failed to launch Capy Canvas GPU UI: {err}");
            std::process::exit(1);
        }
    };
    if let Err(err) = app.wait_configured(Duration::from_secs(30)) {
        eprintln!("{err}");
        std::process::exit(1);
    }
    app.open_files(files);
    app.run_until_closed(Some(&opens));
    drop(instance);
}
