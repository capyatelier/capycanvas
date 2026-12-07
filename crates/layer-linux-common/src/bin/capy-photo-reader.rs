fn main() {
    if let Err(error) = layer_linux_common::photo_reader::run_helper() {
        eprintln!("{}", error.chars().take(1024).collect::<String>());
        std::process::exit(1);
    }
}
