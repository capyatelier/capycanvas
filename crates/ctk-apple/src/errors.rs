use std::ffi::CString;

fn unified_log(text: &str) {
    let Ok(line) = CString::new(text.replace('\0', " ")) else { return };
    unsafe { libc::syslog(libc::LOG_ERR, c"%s".as_ptr(), line.as_ptr()) };
}

pub(crate) fn report_to_unified_log() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        unified_log(&info.to_string());
        previous(info);
    }));
    ctk_loop::set_error_sink(|text| {
        eprintln!("{text}");
        unified_log(text);
    });
}
