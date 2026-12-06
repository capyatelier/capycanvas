use ctk_runtime::platform::{LoopWaker, RuntimeClock};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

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

pub(crate) fn seconds_to_ns(seconds: f64) -> u64 {
    (seconds.max(0.0) * 1_000_000_000.0).round() as u64
}

pub(crate) struct AppleClock;

impl RuntimeClock for AppleClock {
    fn now_ns(&self) -> u64 {
        uptime_ns()
    }
}

#[derive(Default)]
pub(crate) struct CondvarLoopWaker {
    signaled: Mutex<bool>,
    cv: Condvar,
}

impl LoopWaker for CondvarLoopWaker {
    fn wake(&self) {
        *self.signaled.lock().unwrap() = true;
        self.cv.notify_all();
    }

    fn wait_until(&self, deadline_ns: Option<u64>) {
        let mut signaled = self.signaled.lock().unwrap();
        while !*signaled {
            match deadline_ns {
                None => signaled = self.cv.wait(signaled).unwrap(),
                Some(deadline) => {
                    let now = uptime_ns();
                    if now >= deadline {
                        break;
                    }
                    signaled = self.cv.wait_timeout(signaled, Duration::from_nanos(deadline - now)).unwrap().0;
                }
            }
        }
        *signaled = false;
    }
}
