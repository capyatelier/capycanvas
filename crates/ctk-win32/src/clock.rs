use ctk_runtime::platform::RuntimeClock;

pub fn qpc_ticks_to_ns(ticks: u64, freq: u64) -> u64 {
    if freq == 0 {
        return 0;
    }
    ((u128::from(ticks) * 1_000_000_000u128) / u128::from(freq)).min(u128::from(u64::MAX)) as u64
}

fn input_millis_to_qpc_ns(event_ms: u32, tick_ms: u32, receipt_ns: u64) -> u64 {
    if event_ms == 0 { return receipt_ns; }
    let age_ms = tick_ms.wrapping_sub(event_ms) as i32;
    receipt_ns.saturating_sub(u64::from(age_ms.max(0) as u32) * 1_000_000)
}

fn filetime_100ns_to_ms(kernel_100ns: u64, user_100ns: u64) -> f64 {
    (kernel_100ns.saturating_add(user_100ns)) as f64 / 10_000.0
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{filetime_100ns_to_ms, qpc_ticks_to_ns};
    use ctk_runtime::platform::LoopWaker;
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, WAIT_OBJECT_0};
    use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
    use windows::Win32::System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateEventW, CreateWaitableTimerExW,
        GetCurrentThread, GetThreadTimes, INFINITE, SetEvent, SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_HIGHEST,
        TIMER_ALL_ACCESS, WaitForMultipleObjects,
    };

    fn qpc_frequency() -> u64 {
        static FREQ: OnceLock<u64> = OnceLock::new();
        *FREQ.get_or_init(|| {
            let mut freq = 0i64;
            let _ = unsafe { QueryPerformanceFrequency(&mut freq) };
            freq.max(1) as u64
        })
    }

    pub fn qpc_now_ns() -> u64 {
        let mut ticks = 0i64;
        let _ = unsafe { QueryPerformanceCounter(&mut ticks) };
        qpc_ticks_to_ns(ticks.max(0) as u64, qpc_frequency())
    }

    pub(crate) fn qpc_count_to_ns(ticks: i64) -> u64 {
        qpc_ticks_to_ns(ticks.max(0) as u64, qpc_frequency())
    }

    pub(crate) fn pointer_timestamp(info: &windows::Win32::UI::Input::Pointer::POINTER_INFO) -> ctk_runtime::router::InputTimestamp {
        let receipt_ns = qpc_now_ns();
        let event_ns = if info.PerformanceCount != 0 {
            qpc_ticks_to_ns(info.PerformanceCount, qpc_frequency())
        } else {
            input_time_ns(info.dwTime, receipt_ns)
        };
        ctk_runtime::router::InputTimestamp::new(event_ns, receipt_ns)
    }

    pub(crate) fn input_time_ns(event_ms: u32, receipt_ns: u64) -> u64 {
        let tick_ms = unsafe { windows::Win32::System::SystemInformation::GetTickCount() };
        super::input_millis_to_qpc_ns(event_ms, tick_ms, receipt_ns)
    }

    fn ft_to_u64(ft: FILETIME) -> u64 {
        (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
    }

    pub fn raise_input_thread() -> Result<String, String> {
        unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) }.map(|()| "highest".into()).map_err(|error| format!("highest: {error}"))
    }

    pub fn thread_cpu_ms() -> f64 {
        let mut creation = FILETIME::default();
        let mut exit = FILETIME::default();
        let mut kernel = FILETIME::default();
        let mut user = FILETIME::default();
        let ok = unsafe {
            GetThreadTimes(
                GetCurrentThread(),
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
        };
        if ok.is_err() {
            return 0.0;
        }
        filetime_100ns_to_ms(ft_to_u64(kernel), ft_to_u64(user))
    }

    struct OwnedWinHandle(HANDLE);

    unsafe impl Send for OwnedWinHandle {}
    unsafe impl Sync for OwnedWinHandle {}

    impl Drop for OwnedWinHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                let _ = unsafe { CloseHandle(self.0) };
            }
        }
    }

    pub(crate) struct WaitableTimerLoopWaker {
        event: OwnedWinHandle,
        timer: OwnedWinHandle,
    }

    impl WaitableTimerLoopWaker {
        pub(crate) fn new() -> Result<Self, String> {
            let event = unsafe { CreateEventW(None, false, false, None) }
                .map_err(|e| format!("CreateEventW failed: {e}"))?;
            let timer = unsafe {
                CreateWaitableTimerExW(
                    None,
                    None,
                    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                    TIMER_ALL_ACCESS.0,
                )
            }
            .map_err(|e| format!("CreateWaitableTimerExW failed: {e}"))?;
            Ok(Self {
                event: OwnedWinHandle(event),
                timer: OwnedWinHandle(timer),
            })
        }
    }

    impl LoopWaker for WaitableTimerLoopWaker {
        fn wake(&self) {
            let _ = unsafe { SetEvent(self.event.0) };
        }

        fn wait_until(&self, deadline_ns: Option<u64>) {
            let Some(target_ns) = deadline_ns else {
                let handles = [self.event.0];
                let _ = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
                return;
            };
            let now_ns = qpc_now_ns();
            if target_ns <= now_ns {
                return;
            }
            let remaining_100ns = ((target_ns - now_ns) / 100).max(1) as i64;
            let due = -remaining_100ns;
            if unsafe { SetWaitableTimer(self.timer.0, &due, 0, None, None, false) }.is_err() {
                let handles = [self.event.0];
                let ms = ((target_ns - now_ns) / 1_000_000).max(1).min(u64::from(u32::MAX)) as u32;
                let _ = unsafe { WaitForMultipleObjects(&handles, false, ms) };
                return;
            }
            let handles = [self.event.0, self.timer.0];
            let status = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
            if status == WAIT_OBJECT_0 {
                let _ = unsafe { SetWaitableTimer(self.timer.0, &0i64, 0, None, None, false) };
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::{qpc_now_ns, raise_input_thread, thread_cpu_ms};
#[cfg(target_os = "windows")]
pub(crate) use imp::{WaitableTimerLoopWaker, input_time_ns, pointer_timestamp, qpc_count_to_ns};

#[cfg(not(target_os = "windows"))]
pub fn qpc_now_ns() -> u64 {
    ctk_runtime::platform::StdMonotonicClock.now_ns()
}

#[cfg(not(target_os = "windows"))]
pub fn thread_cpu_ms() -> f64 {
    0.0
}

pub(crate) struct Win32Clock;

impl RuntimeClock for Win32Clock {
    fn now_ns(&self) -> u64 {
        qpc_now_ns()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn millisecond_pointer_time_preserves_delivery_delay_across_tick_wrap() {
        let receipt = 20_000_000_000;
        assert_eq!(input_millis_to_qpc_ns(1050, 1500, receipt), receipt - 450_000_000);
        assert_eq!(input_millis_to_qpc_ns(u32::MAX - 9, 10, receipt), receipt - 20_000_000);
        assert_eq!(input_millis_to_qpc_ns(20, 19, receipt), receipt);
        assert_eq!(input_millis_to_qpc_ns(0, 1500, receipt), receipt);
    }

    #[test]
    fn converts_qpc_ticks_and_filetime_without_overflow() {
        assert_eq!(qpc_ticks_to_ns(10_000_000, 10_000_000), 1_000_000_000);
        assert_eq!(
            qpc_ticks_to_ns(3_600 * 10_000_000, 10_000_000),
            3_600_000_000_000
        );
        assert_eq!(qpc_ticks_to_ns(12345, 0), 0);
        assert!((filetime_100ns_to_ms(15_000, 25_000) - 4.0).abs() < 1e-6);
    }
}
