use std::sync::OnceLock;

static ERROR_SINK: OnceLock<fn(&str)> = OnceLock::new();

pub fn set_error_sink(sink: fn(&str)) {
    let _ = ERROR_SINK.set(sink);
}

pub fn report_error(message: impl std::fmt::Display) {
    let text = message.to_string();
    match ERROR_SINK.get() {
        Some(sink) => sink(&text),
        None => eprintln!("{text}"),
    }
}
