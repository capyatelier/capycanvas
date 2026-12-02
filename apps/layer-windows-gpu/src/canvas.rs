use crate::display::{Display, DisplayProbe};
use ctk_win32::{Win32EmbeddedSurface, qpc_now_ns, qpc_ticks_to_ns};
use layer_canvas_host::clock::FRAME_NS;
use layer_canvas_host::display_color::ViewColor;
use layer_canvas_host::frame_clock::FrameClock;
use layer_canvas_host::pacing::{StrokePacer, StrokeTarget};
use layer_canvas_host::surface::{CanvasParent, CanvasSurface, Geometry, LaunchCompletion};
use layer_color::screen::{Chromaticities, CompositorDescription, ScreenColor, Transfer};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWM_TIMING_INFO, DwmGetCompositionTimingInfo};
use windows::Win32::Graphics::Gdi::{
    DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
    MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromWindow,
};
use windows::Win32::System::Performance::QueryPerformanceFrequency;
use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;
use windows::core::PCWSTR;

fn qpc_frequency() -> u64 {
    static FREQ: OnceLock<u64> = OnceLock::new();
    *FREQ.get_or_init(|| {
        let mut freq = 0i64;
        let _ = unsafe { QueryPerformanceFrequency(&mut freq) };
        freq.max(1) as u64
    })
}

fn monitor_refresh_period_ns(hwnd: usize) -> Option<(u64, bool)> {
    if hwnd == 0 {
        return None;
    }
    let monitor = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    let ok = unsafe { GetMonitorInfoW(monitor, &raw mut info.monitorInfo) }.as_bool();
    if !ok {
        return None;
    }
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    if unsafe {
        EnumDisplaySettingsW(
            PCWSTR(info.szDevice.as_ptr()),
            ENUM_CURRENT_SETTINGS,
            &mut mode,
        )
    }
    .as_bool()
        && mode.dmDisplayFrequency > 1
    {
        let period = 1_000_000_000u64 / u64::from(mode.dmDisplayFrequency);
        let primary = (info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY) != 0;
        return Some((period, primary));
    }
    None
}

fn resolve_timing_period(monitor: Option<(u64, bool)>, dwm_period_ns: Option<u64>) -> u64 {
    match (monitor, dwm_period_ns) {
        (Some((mon_period, false)), _) => mon_period,
        (_, Some(dwm_period)) => dwm_period,
        (Some((mon_period, true)), None) => mon_period,
        (None, None) => FRAME_NS,
    }
}

fn query_dwm_timing(monitor: Option<(u64, bool)>) -> (u64, u64) {
    let freq = qpc_frequency();
    let mut info = DWM_TIMING_INFO {
        cbSize: size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    let dwm = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.ok();
    let vblank_ns = dwm
        .map(|()| qpc_ticks_to_ns(info.qpcVBlank, freq))
        .unwrap_or(0);
    let dwm_period_ns = dwm
        .map(|()| qpc_ticks_to_ns(info.qpcRefreshPeriod, freq))
        .filter(|&p| (1_000_000..=1_000_000_000).contains(&p));
    let period_ns = resolve_timing_period(monitor, dwm_period_ns);
    (vblank_ns, period_ns)
}

pub struct Win32CanvasParent {
    hwnd: usize,
    canvas_visual: usize,
    commit_dcomp: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    set_canvas_clip: Arc<dyn Fn([u32; 2]) -> Result<(), String> + Send + Sync>,
}

impl Win32CanvasParent {
    pub fn from_embedded(embedded: &Win32EmbeddedSurface) -> Result<Self, String> {
        if embedded.canvas_visual.is_null() {
            return Err("Win32 DirectComposition canvas visual is unavailable".into());
        }
        Ok(Self {
            hwnd: embedded.hwnd,
            canvas_visual: embedded.canvas_visual as usize,
            commit_dcomp: Arc::clone(&embedded.commit_dcomp),
            set_canvas_clip: Arc::clone(&embedded.set_canvas_clip),
        })
    }
}

impl CanvasParent for Win32CanvasParent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        let mut surface = Win32CanvasSurface {
            hwnd: self.hwnd,
            canvas_visual: self.canvas_visual,
            commit_dcomp: Arc::clone(&self.commit_dcomp),
            set_canvas_clip: Arc::clone(&self.set_canvas_clip),
            clock,
            pacer: StrokePacer::default(),
            probe: DisplayProbe::default(),
            display: Display::default(),
            screen_revision: 1,
            last_geometry: None,
            last_clip: None,
            last_display_poll_ns: 0,
            last_timing_poll_ns: 0,
            last_period_ns: FRAME_NS,
            monitor_period: None,
            initial_commit_requested: AtomicBool::new(false),
            initial_applied: false,
            pending_launch: Mutex::new(VecDeque::new()),
            pending_feedback: VecDeque::new(),
        };
        surface.poll_display();
        surface.poll_timing(qpc_now_ns());
        Ok(Box::new(surface))
    }
}

struct PendingFeedback {
    stroke: StrokeTarget,
    submitted_ns: u64,
}

struct Win32CanvasSurface {
    hwnd: usize,
    canvas_visual: usize,
    commit_dcomp: Arc<dyn Fn() -> Result<(), String> + Send + Sync>,
    set_canvas_clip: Arc<dyn Fn([u32; 2]) -> Result<(), String> + Send + Sync>,
    clock: Arc<FrameClock>,
    pacer: StrokePacer,
    probe: DisplayProbe,
    display: Display,
    screen_revision: u64,
    last_geometry: Option<Geometry>,
    last_clip: Option<[u32; 2]>,
    last_display_poll_ns: u64,
    last_timing_poll_ns: u64,
    last_period_ns: u64,
    monitor_period: Option<(u64, bool)>,
    initial_commit_requested: AtomicBool,
    initial_applied: bool,
    pending_launch: Mutex<VecDeque<Arc<LaunchCompletion>>>,
    pending_feedback: VecDeque<PendingFeedback>,
}

impl Win32CanvasSurface {
    fn poll_display(&mut self) {
        self.last_display_poll_ns = qpc_now_ns();
        self.monitor_period = monitor_refresh_period_ns(self.hwnd);
        let next = self.probe.poll(self.hwnd).clone();
        if next != self.display {
            self.display = next;
            self.screen_revision = self.screen_revision.wrapping_add(1).max(1);
        }
    }

    fn poll_timing(&mut self, now_ns: u64) -> (u64, u64) {
        let (vblank_ns, period_ns) = query_dwm_timing(self.monitor_period);
        self.last_timing_poll_ns = now_ns;
        self.last_period_ns = period_ns;
        let sample_ns = if vblank_ns > 0 { vblank_ns } else { now_ns };
        self.clock.observe(sample_ns, period_ns);
        (vblank_ns, period_ns)
    }
}

impl CanvasSurface for Win32CanvasSurface {
    fn on_surface_configured(&mut self) {
        let _ = (self.commit_dcomp)();
        if let Some(clip) = self.last_clip {
            let _ = (self.set_canvas_clip)(clip);
        }
    }

    fn compositor_gpu(&mut self) -> Result<Option<String>, String> {
        Ok(None)
    }

    fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        wgpu::SurfaceTargetUnsafe::CompositionVisual(self.canvas_visual as *mut c_void)
    }

    fn describe_hdr(&mut self) -> Result<Option<layer_render_wgpu::SdrSurfaceColor>, String> {
        self.poll_display();
        Ok(self.display.hdr_encoding())
    }

    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> {
        Ok(false)
    }

    fn describe_sdr(&mut self) -> Result<ViewColor, String> {
        Ok(ViewColor::Srgb)
    }

    fn dispatch(&mut self) -> Result<(), String> {
        let now_ns = qpc_now_ns();
        if now_ns.saturating_sub(self.last_display_poll_ns) >= 2_000_000_000 {
            self.poll_display();
        }
        let (vblank_ns, period_ns) = if !self.pending_feedback.is_empty()
            || now_ns.saturating_sub(self.last_timing_poll_ns) >= 250_000_000
        {
            self.poll_timing(now_ns)
        } else {
            (0, self.last_period_ns)
        };
        if self.initial_commit_requested.swap(false, Ordering::AcqRel) {
            let _ = (self.commit_dcomp)();
            self.initial_applied = true;
        }
        {
            let mut launch = self.pending_launch.lock().unwrap();
            while let Some(completion) = launch.pop_front() {
                completion.parent_committed();
            }
        }
        while let Some(front) = self.pending_feedback.front() {
            let ready = vblank_ns > front.submitted_ns
                || now_ns.saturating_sub(front.submitted_ns) >= period_ns;
            if !ready {
                break;
            }
            let entry = self.pending_feedback.pop_front().unwrap();
            let presented_ns = if vblank_ns > entry.submitted_ns {
                vblank_ns
            } else {
                now_ns
            };
            self.clock.observe(presented_ns, period_ns);
            let initial = self.clock.initial_stroke_lead(period_ns);
            if let Some(lead) =
                self.pacer
                    .observe_from(entry.stroke, presented_ns, period_ns, initial)
            {
                self.clock.record_stroke_lead(lead, presented_ns);
            }
        }
        Ok(())
    }

    fn take_initial_commit(&mut self) -> bool {
        std::mem::take(&mut self.initial_applied)
    }

    fn synchronize(&mut self, _synchronized: bool) -> Result<(), String> {
        Ok(())
    }

    fn screen_color(&self) -> (u64, ScreenColor) {
        if self.display.hdr && self.display.peak_nits > 0.0 {
            let srgb = Chromaticities::of(layer_core::color::RgbSpace::Srgb);
            (
                self.screen_revision,
                ScreenColor::Described(CompositorDescription {
                    primaries: srgb,
                    target: srgb,
                    transfer: Transfer::Pq,
                    reference_white: layer_core::color::hdr::REFERENCE_WHITE_NITS,
                    target_peak: Some(self.display.peak_nits),
                }),
            )
        } else {
            (self.screen_revision, ScreenColor::Unreported)
        }
    }

    fn feedback_pending(&self) -> bool {
        !self.pending_feedback.is_empty()
    }

    fn watching_display(&self) -> bool {
        true
    }

    fn observe_draw_work(&self, elapsed_ns: u64) {
        self.clock.observe_draw_work(elapsed_ns);
    }

    fn set_clock(&mut self, clock: Arc<FrameClock>) {
        self.clock = clock;
        self.poll_timing(qpc_now_ns());
    }

    fn has_viewport(&self) -> bool {
        true
    }

    fn geometry(&mut self, geometry: Geometry) -> bool {
        let changed = self.last_geometry != Some(geometry);
        self.last_geometry = Some(geometry);
        changed
    }

    fn initial_commit(&self) {
        let _ = (self.commit_dcomp)();
        self.initial_commit_requested.store(true, Ordering::Release);
    }

    fn launch_frame(&self, completion: Arc<LaunchCompletion>) {
        let _ = (self.commit_dcomp)();
        self.pending_launch.lock().unwrap().push_back(completion);
    }

    fn feedback(&mut self, _id: u64, stroke: Option<StrokeTarget>) {
        if let Some(stroke) = stroke {
            self.pending_feedback.push_back(PendingFeedback {
                stroke,
                submitted_ns: qpc_now_ns(),
            });
        }
    }

    fn set_viewport_crop(&mut self, physical: [u32; 2], _scale: i32) {
        let clip = [physical[0].max(1), physical[1].max(1)];
        if self.last_clip != Some(clip) {
            self.last_clip = Some(clip);
            let _ = (self.set_canvas_clip)(clip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_timing_period_prefers_secondary_monitor_then_dwm_then_primary() {
        assert_eq!(
            resolve_timing_period(Some((8_333_333, false)), Some(16_666_666)),
            8_333_333
        );
        assert_eq!(
            resolve_timing_period(Some((8_333_333, true)), Some(16_666_666)),
            16_666_666
        );
        assert_eq!(resolve_timing_period(Some((8_333_333, true)), None), 8_333_333);
        assert_eq!(resolve_timing_period(None, None), FRAME_NS);
    }

    #[test]
    fn feedback_ignores_non_stroke_frames() {
        let mut surface = Win32CanvasSurface {
            hwnd: 0,
            canvas_visual: 0,
            commit_dcomp: Arc::new(|| Ok(())),
            set_canvas_clip: Arc::new(|_| Ok(())),
            clock: Arc::new(FrameClock::new(qpc_now_ns)),
            pacer: StrokePacer::default(),
            probe: DisplayProbe::default(),
            display: Display::default(),
            screen_revision: 1,
            last_geometry: None,
            last_clip: None,
            last_display_poll_ns: 0,
            last_timing_poll_ns: 0,
            last_period_ns: FRAME_NS,
            monitor_period: None,
            initial_commit_requested: AtomicBool::new(false),
            initial_applied: false,
            pending_launch: Mutex::new(VecDeque::new()),
            pending_feedback: VecDeque::new(),
        };
        surface.feedback(1, None);
        assert!(!surface.feedback_pending());
        surface.feedback(
            2,
            Some(StrokeTarget {
                presentation_ns: 100,
                period_ns: 8_333_333,
                lead_ns: 4_000_000,
            }),
        );
        assert!(surface.feedback_pending());
    }
}
