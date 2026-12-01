use std::path::PathBuf;
use std::time::Duration;

fn main() {
    let app = match layer_linux_gpu::launch_app(layer_linux_common::storage::APP_ID, [1200, 900]) {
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
    if let Some(photo_path) = std::env::args().nth(1) {
        if let Err(err) = app.open_photo(PathBuf::from(photo_path)) {
            eprintln!("Failed to open file: {err}");
        }
    }
    while app.is_open() {
        std::thread::sleep(Duration::from_millis(25));
    }
    app.close();
}
