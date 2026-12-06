#[cfg(target_vendor = "apple")]
fn main() {
    if let Err(err) = layer_apple_gpu::run() {
        eprintln!("layer-apple-gpu: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(target_vendor = "apple"))]
fn main() {}
