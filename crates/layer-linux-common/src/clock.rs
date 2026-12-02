pub use layer_canvas_host::clock::FRAME_NS;

pub fn thread_cpu_ms() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) },
        0
    );
    time.tv_sec as f64 * 1000. + time.tv_nsec as f64 / 1_000_000.
}

pub fn monotonic_ns() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    let status = unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut time) };
    debug_assert_eq!(status, 0);
    if status != 0 || time.tv_sec < 0 {
        return 0;
    }
    (time.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(time.tv_nsec.max(0) as u64)
}

pub fn wayland_event_bucket_ns(now_ns: u64, wl_time_ms: u32) -> u64 {
    if wl_time_ms == 0 || now_ns < 1_000_000 {
        return now_ns;
    }
    let now_ms = (now_ns / 1_000_000) as u32;
    let age_ms = now_ms.wrapping_sub(wl_time_ms);
    if age_ms >= 10_000 {
        return now_ns;
    }
    let event_ms = (now_ns / 1_000_000).saturating_sub(u64::from(age_ms));
    event_ms
        .saturating_mul(1_000_000)
        .saturating_add(999_999)
        .min(now_ns)
}

#[cfg(test)]
mod tests {
    use super::wayland_event_bucket_ns;

    #[test]
    fn wayland_event_bucket_ns_disambiguates_4ms_cadence_under_stall() {
        let base_ns = 50_000_000_000u64;
        let sent: Vec<u64> = (0..10).map(|i| base_ns + i * 4_000_000 + 250_000).collect();
        for (idx, &t_sent) in sent.iter().enumerate() {
            let wl_ms = ((t_sent + 100_000) / 1_000_000) as u32;
            let delayed_receipt = t_sent + 25_000_000;
            let bucket = wayland_event_bucket_ns(delayed_receipt, wl_ms);
            let matched = sent.partition_point(|&s| s <= bucket).saturating_sub(1);
            assert_eq!(matched, idx);
        }
    }

    #[test]
    fn wayland_event_bucket_ns_handles_millisecond_boundary_crossing() {
        let s0 = 80_100_950_000u64;
        let s1 = s0 + 4_000_000;
        let samples = [s0, s1];
        let wl_ms_0 = ((s0 + 100_000) / 1_000_000) as u32;
        let receipt = s0 + 12_000_000;
        let bucket = wayland_event_bucket_ns(receipt, wl_ms_0);
        let matched = samples.partition_point(|&s| s <= bucket).saturating_sub(1);
        assert_eq!(matched, 0);
    }
}
