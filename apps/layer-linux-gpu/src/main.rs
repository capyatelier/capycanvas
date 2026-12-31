use std::time::Duration;

use ctk_wayland::{Claim, Connection, Launches, SingleInstance, launch_token};

fn main() {
    let token = launch_token();
    let launches = Launches::new(token.clone());
    layer_linux_common::storage::open_installed_app_folders();
    let Some(launch) = layer_ui_owner::launch_args(std::env::args().skip(1)) else { std::process::exit(1) };
    let files = launch.files;
    let opens = layer_ui_owner::ForwardedOpens::default();
    let forward = opens.clone();
    let bus_name = format!("{}.Gpu", layer_linux_common::storage::APP_ID);
    let instance = match SingleInstance::claim(&bus_name, &files, token.as_deref(), launches.clone(), Box::new(move |files| forward.open(files))) {
        Ok(Claim::Forwarded) => {
            #[cfg(feature = "bench")]
            if let Some(bench) = &launch.bench {
                layer_ui_owner::bench::refuse_forwarded(bench, &bench_host());
            }
            return;
        }
        Ok(Claim::Primary(instance)) => Some(instance),
        Err(err) => {
            eprintln!("Files opened from other launches will start another window: {err}");
            None
        }
    };
    let connection = match Connection::connect_to_env() {
        Ok(connection) => connection,
        Err(err) => {
            drop(instance);
            if ctk_wayland::launched_on_x11() { layer_linux_gpu::explain_x11_session() } else { eprintln!("Failed to launch Capy Canvas GPU UI: {err}") }
            std::process::exit(1);
        }
    };
    let app = match layer_linux_gpu::launch_app(layer_linux_common::storage::APP_ID, launch.window_size.unwrap_or([1200, 900]), connection, launches) {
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
    #[cfg(feature = "bench")]
    let (files, bench) = match launch.bench {
        Some(bench) => (Vec::new(), Some(layer_ui_owner::bench::start(&app, layer_ui_owner::bench::BenchLaunch::desktop(bench, ctk_wayland::raise_input_thread), bench_host()))),
        None => (files, None),
    };
    app.open_files(files);
    app.run_until_closed(Some(&opens));
    drop(instance);
    #[cfg(feature = "bench")]
    if let Some(bench) = bench {
        std::process::exit(bench.exit_code());
    }
}

#[cfg(feature = "bench")]
fn bench_host() -> layer_ui_owner::bench::BenchHost {
    layer_ui_owner::bench::BenchHost { platform: "linux", app_id: layer_linux_common::storage::APP_ID.into(), thermal: || layer_ui_owner::bench::Thermal::UNKNOWN }
}
