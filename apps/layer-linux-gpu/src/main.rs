use std::sync::mpsc;
use std::time::Duration;

use ctk_wayland::{Claim, SingleInstance};

const POLL: Duration = Duration::from_millis(25);

fn main() {
    let Some(launch) = layer_ui_owner::launch_args(std::env::args().skip(1)) else { std::process::exit(1) };
    let files = launch.files;
    let (open_tx, open_rx) = mpsc::channel();
    let bus_name = format!("{}.Gpu", layer_linux_common::storage::APP_ID);
    let instance = match SingleInstance::claim(&bus_name, &files, Box::new(move |files| { let _ = open_tx.send(files); })) {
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
    while app.is_open() {
        match open_rx.recv_timeout(POLL) {
            Ok(files) => app.open_files(files),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => std::thread::sleep(POLL),
        }
    }
    drop(instance);
    app.close();
}
