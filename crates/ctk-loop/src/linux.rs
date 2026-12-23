use crate::{LoopHost, LoopWaker, RuntimeClock, ThreadLoopHost};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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

pub fn thread_cpu_ms() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    unsafe {
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts);
    }
    ts.tv_sec as f64 * 1000.0 + ts.tv_nsec as f64 / 1_000_000.0
}

pub fn loop_host() -> Arc<dyn LoopHost> {
    Arc::new(ThreadLoopHost::new(Arc::new(MonotonicClock), Arc::new(|| Ok(Arc::new(EventFdLoopWaker::new()?) as Arc<dyn LoopWaker>))))
}

const INPUT_NICE: libc::c_int = -8;

pub fn raise_input_thread() -> Result<String, String> {
    match unsafe { libc::setpriority(libc::PRIO_PROCESS, libc::gettid() as libc::id_t, INPUT_NICE) } {
        0 => Ok(format!("nice {INPUT_NICE}")),
        _ => Err(format!("nice {INPUT_NICE}: {}", std::io::Error::last_os_error())),
    }
}

pub struct MonotonicClock;

impl RuntimeClock for MonotonicClock {
    fn now_ns(&self) -> u64 {
        monotonic_ns()
    }
}

pub struct EventFdLoopWaker {
    eventfd: OwnedFd,
    timerfd: OwnedFd,
    armed_deadline: AtomicU64,
}

impl EventFdLoopWaker {
    pub fn new() -> Result<Self, String> {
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
