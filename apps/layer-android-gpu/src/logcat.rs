use std::ffi::CString;
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;

const ANDROID_LOG_WARN: libc::c_int = 5;

#[link(name = "log")]
unsafe extern "C" {
    fn __android_log_write(priority: libc::c_int, tag: *const libc::c_char, text: *const libc::c_char) -> libc::c_int;
}

pub fn forward_stderr(tag: &'static str) {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 || unsafe { libc::dup2(fds[1], libc::STDERR_FILENO) } < 0 {
        return;
    }
    unsafe { libc::close(fds[1]) };
    let reader = BufReader::new(unsafe { std::fs::File::from_raw_fd(fds[0]) });
    let tag = CString::new(tag).unwrap_or_default();
    let _ = std::thread::Builder::new().name("capy-stderr".into()).spawn(move || {
        for line in reader.lines().map_while(Result::ok) {
            if let Ok(text) = CString::new(line) {
                unsafe { __android_log_write(ANDROID_LOG_WARN, tag.as_ptr(), text.as_ptr()) };
            }
        }
    });
}
