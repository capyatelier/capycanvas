use ctk_runtime::platform::RuntimeClock;
use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};
use std::sync::{Once, OnceLock};
use std::time::Duration;

const INPUT_COMPUTATION: Duration = Duration::from_micros(500);
const INPUT_CONSTRAINT: Duration = Duration::from_millis(1);

#[repr(C)]
#[derive(Clone, Copy)]
struct Timebase {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn mach_timebase_info(info: *mut Timebase) -> libc::kern_return_t;
    fn mach_wait_until(deadline: u64) -> libc::kern_return_t;
}

fn mach_ticks(ns: u64) -> u64 {
    static TIMEBASE: OnceLock<Timebase> = OnceLock::new();
    let Timebase { numer, denom } = *TIMEBASE.get_or_init(|| {
        let mut timebase = Timebase { numer: 1, denom: 1 };
        unsafe { mach_timebase_info(&mut timebase) };
        timebase
    });
    u64::try_from((u128::from(ns) * u128::from(denom)).div_ceil(u128::from(numer.max(1)))).unwrap_or(u64::MAX)
}

pub fn raise_input_thread(period: Duration) -> Result<String, String> {
    static LATENCY_CRITICAL: Once = Once::new();
    LATENCY_CRITICAL.call_once(|| objc2::rc::autoreleasepool(|_| {
        let options = NSActivityOptions::UserInitiated | NSActivityOptions::LatencyCritical;
        std::mem::forget(NSProcessInfo::processInfo().beginActivityWithOptions_reason(options, &NSString::from_str("Replaying a brush bench plan")));
    }));
    if let error @ 1.. = unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) } {
        return Err(format!("user_interactive: {}", std::io::Error::from_raw_os_error(error)));
    }
    let ticks = |duration: Duration| u32::try_from(mach_ticks(u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX))).unwrap_or(u32::MAX);
    let mut policy = libc::thread_time_constraint_policy {
        period: ticks(period), computation: ticks(INPUT_COMPUTATION), constraint: ticks(INPUT_CONSTRAINT), preemptible: 1,
    };
    let thread = unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) };
    let flavor = libc::THREAD_TIME_CONSTRAINT_POLICY as libc::thread_policy_flavor_t;
    match unsafe { libc::thread_policy_set(thread, flavor, (&raw mut policy).cast(), libc::THREAD_TIME_CONSTRAINT_POLICY_COUNT) } {
        libc::KERN_SUCCESS => Ok("user_interactive, latency_critical, time_constraint".into()),
        refused => Err(format!("user_interactive, latency_critical; time_constraint refused with kern_return {refused}")),
    }
}

pub fn wait_until_uptime_ns(deadline_ns: u64) {
    while uptime_ns() < deadline_ns {
        unsafe { mach_wait_until(mach_ticks(deadline_ns)) };
    }
}

fn clock_ns(clock: libc::clockid_t) -> u64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    if unsafe { libc::clock_gettime(clock, &mut time) } != 0 {
        return 0;
    }
    (time.tv_sec.max(0) as u64).saturating_mul(1_000_000_000).saturating_add(time.tv_nsec.max(0) as u64)
}

pub fn uptime_ns() -> u64 {
    clock_ns(libc::CLOCK_UPTIME_RAW)
}

pub fn thread_cpu_ms() -> f64 {
    clock_ns(libc::CLOCK_THREAD_CPUTIME_ID) as f64 / 1_000_000.0
}


pub(crate) struct AppleClock;

impl RuntimeClock for AppleClock {
    fn now_ns(&self) -> u64 {
        uptime_ns()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_input_thread_runs_under_a_time_constraint_and_wakes_at_its_deadline() {
        std::thread::spawn(|| {
            assert_eq!(raise_input_thread(Duration::from_nanos(4_166_667)).as_deref(), Ok("user_interactive, latency_critical, time_constraint"));
            let deadlines: Vec<u64> = (1..=24).map(|slot| uptime_ns() + slot * 4_166_667).collect();
            let late: Vec<u64> = deadlines.iter().map(|&deadline| {
                wait_until_uptime_ns(deadline);
                uptime_ns() - deadline
            }).collect();
            assert!(late.iter().all(|&late| late < 2_000_000), "{late:?}");
        }).join().unwrap();
    }
}
