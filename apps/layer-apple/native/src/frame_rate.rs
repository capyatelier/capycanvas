use layer_host::CanvasFrameRate;
use std::sync::{Arc, Mutex, MutexGuard};

const GLASS_SAMPLES: usize = 15;
const LATEST_GLASS_REFRESHES: u64 = 3;
const SAME_REFRESH_NS: u64 = 500_000;

pub struct FrameRateObserver {
    rate: Arc<CanvasFrameRate>,
    glass: Mutex<GlassLatency>,
}
impl FrameRateObserver {
    fn glass(&self) -> MutexGuard<'_, GlassLatency> { self.glass.lock().unwrap_or_else(|e| e.into_inner()) }
}

#[derive(Default)]
struct GlassLatency {
    refresh: u64,
    recent: [u64; GLASS_SAMPLES],
    next: usize,
    full: bool,
}
impl GlassLatency {
    fn measured_at(&self, refresh: u64) -> bool { self.refresh.abs_diff(refresh) < SAME_REFRESH_NS }
    fn presented(&mut self, presented: u64, target: u64, refresh: u64) {
        if presented == 0 || refresh == 0 { return; }
        let Some(latency) = presented.checked_sub(target) else { return; };
        if !self.measured_at(refresh) { *self = Self { refresh, ..Self::default() }; }
        self.recent[self.next] = latency;
        self.next = (self.next + 1) % GLASS_SAMPLES;
        self.full |= self.next == 0;
    }
    fn presentation(&self, target: u64, refresh: u64) -> u64 {
        if !self.full || !self.measured_at(refresh) { return target.saturating_add(refresh); }
        let mut recent = self.recent;
        recent.sort_unstable();
        target.saturating_add(recent[GLASS_SAMPLES / 2].clamp(refresh, refresh.saturating_mul(LATEST_GLASS_REFRESHES)))
    }
}

/// # Safety
/// The app belongs to the calling render owner. Release each returned observer once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_frame_rate_observer(app: u64) -> *const FrameRateObserver {
    super::handles::app(app).map_or(std::ptr::null(), |app| Box::into_raw(Box::new(FrameRateObserver {
        rate: app.host.canvas_frame_rate.clone(),
        glass: Mutex::default(),
    })))
}

/// # Safety
/// A nonnull observer was returned by capy_apple_frame_rate_observer and is unreleased.
/// Its release must not race this call. Calls may run on any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_frame_rate_presented(
    observer: *const FrameRateObserver, presented_ns: u64, observed_ns: u64, target_ns: u64, refresh_ns: u64,
) {
    if let Some(observer) = unsafe { observer.as_ref() } {
        observer.rate.presented(presented_ns, observed_ns);
        observer.glass().presented(presented_ns, target_ns, refresh_ns);
    }
}

/// # Safety
/// As capy_apple_frame_rate_presented.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_frame_rate_presentation(observer: *const FrameRateObserver, target_ns: u64, refresh_ns: u64) -> u64 {
    unsafe { observer.as_ref() }
        .map_or(target_ns.saturating_add(refresh_ns), |observer| observer.glass().presentation(target_ns, refresh_ns))
}

/// # Safety
/// A nonnull observer was returned by capy_apple_frame_rate_observer and is unreleased.
/// No presentation calls may use it after release.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_frame_rate_observer_release(observer: *const FrameRateObserver) {
    if !observer.is_null() { drop(unsafe { Box::from_raw(observer.cast_mut()) }); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_render::FrameRateSource;

    const REFRESH: u64 = 8_335_250;
    const COMPOSITED: u64 = 12_510_000;

    struct Surface { app: u64, observer: *const FrameRateObserver }
    impl Surface {
        fn new() -> Self {
            let app = super::super::capy_apple_create(0);
            Self { app, observer: unsafe { capy_apple_frame_rate_observer(app) } }
        }
        fn present(&self, target: u64, refresh: u64, presented: u64) {
            unsafe { capy_apple_frame_rate_presented(self.observer, presented, presented, target, refresh); }
        }
        fn aim(&self, target: u64, refresh: u64) -> u64 {
            unsafe { capy_apple_frame_rate_presentation(self.observer, target, refresh) }.saturating_sub(target)
        }
        fn learn(&self, refresh: u64, latencies: impl IntoIterator<Item = u64>) {
            for (frame, latency) in latencies.into_iter().enumerate() {
                let target = 1_000_000_000 + frame as u64 * refresh;
                self.present(target, refresh, target + latency);
            }
        }
    }
    impl Drop for Surface {
        fn drop(&mut self) {
            unsafe {
                capy_apple_frame_rate_observer_release(self.observer);
                super::super::capy_apple_destroy(self.app);
            }
        }
    }

    #[test]
    fn frames_aim_at_the_median_measured_glass_time_after_their_link_target() {
        let surface = Surface::new();
        assert_eq!(surface.aim(2_000_000_000, REFRESH), REFRESH, "frames aim one refresh late before any feedback");
        surface.learn(REFRESH, [COMPOSITED; GLASS_SAMPLES - 1]);
        for frame in 0..GLASS_SAMPLES as u64 { surface.present(1_500_000_000 + frame * REFRESH, REFRESH, 0); }
        assert_eq!(surface.aim(2_000_000_000, REFRESH), REFRESH, "zero presentation times are not measurements");
        surface.learn(REFRESH, [COMPOSITED]);
        assert_eq!(surface.aim(2_000_000_000, REFRESH), COMPOSITED, "the next frames aim at the measured glass time");
        surface.learn(REFRESH, [41_680_000, 2_000_000, 25_010_000, 87_500_000, 0, 33_340_000, 58_340_000]);
        assert_eq!(surface.aim(3_000_000_000, REFRESH), COMPOSITED, "late and early outliers do not move the aim");
        surface.learn(REFRESH, [REFRESH + 3_000; GLASS_SAMPLES]);
        assert_eq!(surface.aim(3_000_000_000, REFRESH), REFRESH + 3_000, "canvas-only frames aim at their own glass time");
    }

    #[test]
    fn glass_aim_stays_within_one_to_three_refreshes_and_restarts_for_a_new_refresh_or_surface() {
        let surface = Surface::new();
        surface.learn(REFRESH, [1_000_000; GLASS_SAMPLES]);
        assert_eq!(surface.aim(2_000_000_000, REFRESH), REFRESH);
        surface.learn(REFRESH, [80_000_000; GLASS_SAMPLES]);
        assert_eq!(surface.aim(2_000_000_000, REFRESH), 3 * REFRESH);
        surface.learn(REFRESH, [COMPOSITED; GLASS_SAMPLES]);
        assert_eq!(surface.aim(2_000_000_000, REFRESH + 1_200), COMPOSITED, "link period jitter keeps the measured aim");
        let slower = 2 * REFRESH;
        assert_eq!(surface.aim(2_000_000_000, slower), slower, "a new refresh rate aims one refresh late until measured");
        surface.learn(slower, [20_840_000; GLASS_SAMPLES - 1]);
        assert_eq!(surface.aim(2_000_000_000, slower), slower);
        surface.learn(slower, [20_840_000]);
        assert_eq!(surface.aim(2_000_000_000, slower), 20_840_000);
        assert_eq!(surface.aim(2_000_000_000, REFRESH), REFRESH, "a refresh rate change restarts the measurement");
        let replacement = unsafe { capy_apple_frame_rate_observer(surface.app) };
        assert_eq!(unsafe { capy_apple_frame_rate_presentation(replacement, 2_000_000_000, slower) }, 2_000_000_000 + slower,
            "a new surface aims one refresh late until measured");
        unsafe { capy_apple_frame_rate_observer_release(replacement); }
        assert_eq!(unsafe { capy_apple_frame_rate_presentation(std::ptr::null(), 2_000_000_000, REFRESH) }, 2_000_000_000 + REFRESH);
    }

    #[test]
    fn drawable_feedback_survives_app_retirement_without_owner_access() {
        let app = super::super::capy_apple_create(1);
        assert_ne!(app, 0);
        let observer = unsafe { capy_apple_frame_rate_observer(app) };
        assert!(!observer.is_null());
        unsafe { super::super::capy_apple_destroy(app); }
        let address = observer as usize;
        std::thread::spawn(move || unsafe { capy_apple_frame_rate_presented(address as *const FrameRateObserver, 1, 1, 0, 0); }).join().unwrap();
        let rate = unsafe { &*observer }.rate.sample().unwrap();
        assert_eq!(rate.source, FrameRateSource::Presented);
        assert_eq!(rate.fps, 1.);
        unsafe { capy_apple_frame_rate_observer_release(observer); }
    }

    #[test]
    fn detaching_retires_callbacks_and_new_observers_use_the_current_surface() {
        let app = super::super::capy_apple_create(0);
        let previous = unsafe { capy_apple_frame_rate_observer(app) };
        assert!(!previous.is_null());
        assert_eq!(unsafe { super::super::capy_apple_detach(app) }, 0);
        let current = unsafe { capy_apple_frame_rate_observer(app) };
        assert!(!current.is_null());
        assert_ne!(previous, current);
        unsafe { capy_apple_frame_rate_presented(previous, 1, 1, 0, 0); }
        assert!(unsafe { &*current }.rate.sample().is_none());
        unsafe { capy_apple_frame_rate_presented(current, 2, 1, 0, 0); }
        assert!(unsafe { &*current }.rate.sample().is_none());
        unsafe { capy_apple_frame_rate_presented(current, 1, 1, 0, 0); }
        assert_eq!(unsafe { &*current }.rate.sample().unwrap().source, FrameRateSource::Presented);
        unsafe {
            capy_apple_frame_rate_observer_release(previous);
            capy_apple_frame_rate_observer_release(current);
            super::super::capy_apple_destroy(app);
        }
    }

    #[test]
    fn absent_observers_are_safe_without_a_live_session() {
        assert!(unsafe { capy_apple_frame_rate_observer(0) }.is_null());
        unsafe {
            capy_apple_frame_rate_presented(std::ptr::null(), 1, 1, 0, 0);
            capy_apple_frame_rate_observer_release(std::ptr::null());
        }
    }
}
