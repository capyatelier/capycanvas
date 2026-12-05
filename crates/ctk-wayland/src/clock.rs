use ctk_runtime::platform::{LoopWaker, RuntimeClock};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) fn monotonic_ns() -> u64 {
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

#[derive(Default)]
pub(crate) struct WaylandEventClock(contact_gestures::DeviceMillisClock);

impl WaylandEventClock {
    pub(crate) fn timestamp_ns(&self, ms: u32, receipt_ns: u64) -> u64 {
        let receipt_ms = receipt_ns / 1_000_000;
        let age_ms = (receipt_ms as u32).wrapping_sub(ms);
        let bucket = (age_ms < 10_000 && u64::from(age_ms) <= receipt_ms).then(|| {
            let start_ns = (receipt_ms - u64::from(age_ms)) * 1_000_000;
            start_ns.saturating_add(999_999).min(receipt_ns)
        });
        self.0.timestamp_ns(ms, receipt_ns, bucket)
    }
}

pub(crate) fn thread_cpu_ms() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts);
    }
    ts.tv_sec as f64 * 1000.0 + ts.tv_nsec as f64 / 1_000_000.0
}

pub(crate) struct LinuxClock;

impl RuntimeClock for LinuxClock {
    fn now_ns(&self) -> u64 {
        monotonic_ns()
    }
}

pub(crate) struct EventFdLoopWaker {
    eventfd: OwnedFd,
    timerfd: OwnedFd,
    armed_deadline: AtomicU64,
}

impl EventFdLoopWaker {
    pub(crate) fn new() -> Result<Self, String> {
        let efd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if efd < 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let tfd = unsafe {
            libc::timerfd_create(
                libc::CLOCK_MONOTONIC,
                libc::TFD_NONBLOCK | libc::TFD_CLOEXEC,
            )
        };
        if tfd < 0 {
            let err = std::io::Error::last_os_error().to_string();
            unsafe { libc::close(efd) };
            return Err(err);
        }
        Ok(Self {
            eventfd: unsafe { OwnedFd::from_raw_fd(efd) },
            timerfd: unsafe { OwnedFd::from_raw_fd(tfd) },
            armed_deadline: AtomicU64::new(0),
        })
    }

    fn arm_timer(&self, deadline_ns: Option<u64>) {
        let target = deadline_ns.map(|ns| ns.max(1)).unwrap_or(0);
        if self.armed_deadline.swap(target, Ordering::Relaxed) == target && target == 0 {
            return;
        }
        let spec = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: if target == 0 {
                libc::timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                }
            } else {
                libc::timespec {
                    tv_sec: (target / 1_000_000_000) as libc::time_t,
                    tv_nsec: (target % 1_000_000_000) as libc::c_long,
                }
            },
        };
        let flags = if target == 0 {
            0
        } else {
            libc::TFD_TIMER_ABSTIME
        };
        unsafe {
            libc::timerfd_settime(
                self.timerfd.as_raw_fd(),
                flags,
                &spec,
                std::ptr::null_mut(),
            );
        }
    }

    fn drain_fd(fd: libc::c_int) {
        let mut buf = 0u64;
        loop {
            let n = unsafe {
                libc::read(
                    fd,
                    (&mut buf as *mut u64).cast::<libc::c_void>(),
                    std::mem::size_of::<u64>(),
                )
            };
            if n <= 0 {
                break;
            }
        }
    }
}

impl LoopWaker for EventFdLoopWaker {
    fn wake(&self) {
        let value = 1u64;
        unsafe {
            libc::write(
                self.eventfd.as_raw_fd(),
                (&value as *const u64).cast::<libc::c_void>(),
                std::mem::size_of::<u64>(),
            );
        }
    }

    fn wait_until(&self, deadline_ns: Option<u64>) {
        self.arm_timer(deadline_ns);
        let mut fds = [
            libc::pollfd {
                fd: self.eventfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: self.timerfd.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let nfds = if deadline_ns.is_some() { 2 } else { 1 };
        unsafe {
            libc::poll(fds.as_mut_ptr(), nfds, -1);
        }
        if (fds[0].revents & libc::POLLIN) != 0 {
            Self::drain_fd(self.eventfd.as_raw_fd());
        }
        if nfds == 2 && (fds[1].revents & libc::POLLIN) != 0 {
            Self::drain_fd(self.timerfd.as_raw_fd());
            self.armed_deadline.store(0, Ordering::Relaxed);
        }
    }
}
