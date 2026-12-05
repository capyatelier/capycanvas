pub mod power;

pub fn twelve_hour(preference: Option<&str>, locale_format: &str) -> bool {
    match preference {
        Some("12h") => true,
        Some("24h") => false,
        _ => ["%I", "%l", "%p", "%r"].iter().any(|p| locale_format.contains(p)),
    }
}

pub fn local_clock(preference: Option<&str>) -> Option<(String, std::time::Duration)> {
    use std::{ffi::CStr, mem::MaybeUninit, time::Duration};
    unsafe {
        let sampled = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        let now: libc::time_t = sampled.as_secs().try_into().ok()?;
        let mut tm = MaybeUninit::<libc::tm>::uninit();
        if libc::localtime_r(&now, tm.as_mut_ptr()).is_null() { return None; }
        let tm = tm.assume_init();
        let locale = libc::newlocale(libc::LC_TIME_MASK, c"".as_ptr(), std::ptr::null_mut());
        let mut text = [0u8; 128];
        let mut twelve = twelve_hour(preference, "");
        let length = if locale.is_null() {
            let format = if twelve { c"%I:%M %p" } else { c"%H:%M" };
            libc::strftime(text.as_mut_ptr().cast(), text.len(), format.as_ptr(), &tm)
        } else {
            let time_format = libc::nl_langinfo_l(libc::T_FMT, locale);
            if !time_format.is_null() {
                twelve = twelve_hour(preference, &CStr::from_ptr(time_format).to_string_lossy());
            }
            let format = if twelve { c"%I:%M %p" } else { c"%H:%M" };
            let length = libc::strftime_l(text.as_mut_ptr().cast(), text.len(), format.as_ptr(), &tm, locale);
            libc::freelocale(locale);
            length
        };
        let clock = std::str::from_utf8(&text[..length]).ok()?.trim();
        if clock.is_empty() { return None; }
        let clock = if twelve { clock.trim_start_matches('0') } else { clock };
        let millis = sampled.as_millis();
        Some((clock.to_owned(), Duration::from_millis((60_000 - millis % 60_000) as u64)))
    }
}
