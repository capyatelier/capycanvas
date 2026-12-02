use layer_host::CanvasFrameRate;
use std::sync::{Arc, Mutex, MutexGuard};

const GLASS_SAMPLES: usize = 15;
const LATEST_GLASS_NS: u64 = 64_000_000;

pub struct FrameRateObserver {
    rate: Arc<CanvasFrameRate>,
    glass: Mutex<GlassLatency>,
}
impl FrameRateObserver {
    fn glass(&self) -> MutexGuard<'_, GlassLatency> { self.glass.lock().unwrap_or_else(|e| e.into_inner()) }
}

#[derive(Default)]
struct GlassLatency {
    recent: [u64; GLASS_SAMPLES],
    next: usize,
    full: bool,
}
impl GlassLatency {
    fn presented(&mut self, presented: u64, target: u64) {
        if presented == 0 || target == 0 { return; }
        self.recent[self.next] = presented.saturating_sub(target).min(LATEST_GLASS_NS);
        self.next = (self.next + 1) % GLASS_SAMPLES;
        self.full |= self.next == 0;
    }
    fn presentation(&self, target: u64) -> u64 {
        if !self.full { return target; }
        let mut recent = self.recent;
        recent.sort_unstable();
        target.saturating_add(recent[GLASS_SAMPLES / 2])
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
    observer: *const FrameRateObserver, presented_ns: u64, observed_ns: u64, target_ns: u64,
) {
    if let Some(observer) = unsafe { observer.as_ref() } {
        observer.rate.presented(presented_ns, observed_ns);
        observer.glass().presented(presented_ns, target_ns);
    }
}

/// # Safety
/// As capy_apple_frame_rate_presented.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn capy_apple_frame_rate_presentation(observer: *const FrameRateObserver, target_ns: u64) -> u64 {
    unsafe { observer.as_ref() }.map_or(target_ns, |observer| observer.glass().presentation(target_ns))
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

    const PERIOD: u64 = 8_335_250;
    const TARGET: u64 = 9_000_000_000;
    const COMPOSITED: u64 = 12_510_000;

    struct Surface { app: u64, observer: *const FrameRateObserver }
    impl Surface {
        fn new() -> Self {
            let app = super::super::capy_apple_create(0);
            Self { app, observer: unsafe { capy_apple_frame_rate_observer(app) } }
        }
        fn present(&self, target: u64, presented: u64) {
            unsafe { capy_apple_frame_rate_presented(self.observer, presented, presented, target); }
        }
        fn aim(&self) -> u64 { unsafe { capy_apple_frame_rate_presentation(self.observer, TARGET) - TARGET } }
        fn learn(&self, delays: impl IntoIterator<Item = u64>) {
            for (frame, delay) in delays.into_iter().enumerate() {
                let target = 1_000_000_000 + frame as u64 * PERIOD;
                self.present(target, target + delay);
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
    fn frames_aim_at_their_link_target_until_fifteen_frames_reach_the_glass() {
        let surface = Surface::new();
        assert_eq!(surface.aim(), 0, "frames aim at their link target before any feedback");
        surface.learn([COMPOSITED; GLASS_SAMPLES - 1]);
        for frame in 0..GLASS_SAMPLES as u64 {
            let target = 1_500_000_000 + frame * PERIOD;
            surface.present(target, 0);
            surface.present(0, target + COMPOSITED);
        }
        assert_eq!(surface.aim(), 0, "zero presentation times and frames without a link target are not measurements");
        surface.learn([COMPOSITED]);
        assert_eq!(surface.aim(), COMPOSITED, "the next frames aim at the measured glass time");
        surface.learn([41_680_000, 2_000_000, 25_010_000, 87_500_000, 0, 33_340_000, 58_340_000]);
        assert_eq!(surface.aim(), COMPOSITED, "late and early outliers do not move the aim");
        let replacement = unsafe { capy_apple_frame_rate_observer(surface.app) };
        assert_eq!(unsafe { capy_apple_frame_rate_presentation(replacement, TARGET) }, TARGET,
            "a new surface aims at its link target until measured");
        unsafe { capy_apple_frame_rate_observer_release(replacement); }
        assert_eq!(unsafe { capy_apple_frame_rate_presentation(std::ptr::null(), TARGET) }, TARGET);
    }

    #[test]
    fn frames_aim_at_the_glass_delays_measured_on_both_ipads() {
        for (case, delays, aim) in [
            ("A10X CADisplayLink, composited", [[8_340_000; 2].as_slice(), &[12_510_000; 11], &[12_530_000; 2]], 12_510_000),
            ("A10X CADisplayLink, canvas only", [&[8_350_000; 15], &[], &[]], 8_350_000),
            ("M4 UIUpdateLink, from the completion deadline", [&[12_330_000; 12], &[20_670_000; 3], &[]], 12_330_000),
            ("M4 CADisplayLink", [&[8_340_000; 1], &[16_680_000; 13], &[25_020_000; 1]], 16_680_000),
        ] {
            let surface = Surface::new();
            surface.learn(delays.concat());
            assert_eq!(surface.aim(), aim, "{case}");
        }
    }

    #[test]
    fn the_aim_follows_any_measured_delay_up_to_64_ms_whatever_the_link_rate() {
        let surface = Surface::new();
        surface.learn([4_170_000; GLASS_SAMPLES]);
        assert_eq!(surface.aim(), 4_170_000, "frames that reach the glass within one refresh aim there");
        surface.learn([29_000_000; GLASS_SAMPLES]);
        assert_eq!(surface.aim(), 29_000_000, "frames that reach the glass more than three refreshes late aim there");
        surface.learn([16_680_000; GLASS_SAMPLES]);
        surface.learn([33_360_000; GLASS_SAMPLES / 2]);
        assert_eq!(surface.aim(), 16_680_000, "a slower link keeps the measured aim until most recent frames land later");
        surface.learn([33_360_000]);
        assert_eq!(surface.aim(), 33_360_000);
        for frame in 0..=GLASS_SAMPLES as u64 / 2 {
            let target = 2_000_000_000 + frame * PERIOD;
            surface.present(target, target - 1_000_000);
        }
        assert_eq!(surface.aim(), 0, "frames shown before their target count as reaching the glass on time");
        surface.learn([87_500_000; GLASS_SAMPLES]);
        assert_eq!(surface.aim(), 64_000_000, "a stalled display aims no more than 64 ms late");
    }

    #[test]
    fn drawable_feedback_survives_app_retirement_without_owner_access() {
        let app = super::super::capy_apple_create(1);
        assert_ne!(app, 0);
        let observer = unsafe { capy_apple_frame_rate_observer(app) };
        assert!(!observer.is_null());
        unsafe { super::super::capy_apple_destroy(app); }
        let address = observer as usize;
        std::thread::spawn(move || unsafe { capy_apple_frame_rate_presented(address as *const FrameRateObserver, 1, 1, 0); }).join().unwrap();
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
        unsafe { capy_apple_frame_rate_presented(previous, 1, 1, 0); }
        assert!(unsafe { &*current }.rate.sample().is_none());
        unsafe { capy_apple_frame_rate_presented(current, 2, 1, 0); }
        assert!(unsafe { &*current }.rate.sample().is_none());
        unsafe { capy_apple_frame_rate_presented(current, 1, 1, 0); }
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
            capy_apple_frame_rate_presented(std::ptr::null(), 1, 1, 0);
            capy_apple_frame_rate_observer_release(std::ptr::null());
        }
    }
}
