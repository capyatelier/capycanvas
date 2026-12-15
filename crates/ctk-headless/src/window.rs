use crate::clock::{DEFAULT_INITIAL_TIME_NS, DEFAULT_REFRESH_HZ};
use crate::input::ImeState;
use crate::surface::{PopupSlot, PresentationMode};
use ctk::WindowInsets;
use ctk_runtime::state::DisplayRotation;
use ctk_scene::CursorIcon;

#[derive(Clone, Debug)]
pub struct HeadlessWindowConfig {
    pub app_id: String,
    pub initial_size: [u32; 2],
    maximized_size: [u32; 2],
    scale: f64,
    pub(crate) refresh_hz: f64,
    pub(crate) initial_time_ns: u64,
    pub(crate) presentation_mode: PresentationMode,
    pub(crate) surface_format: wgpu::TextureFormat,
    pub(crate) form_factor: ctk_runtime::platform::FormFactor,
    pub(crate) stepped: bool,
    pub(crate) composed_chrome: bool,
}

impl Default for HeadlessWindowConfig {
    fn default() -> Self {
        Self {
            app_id: "ctk.headless".into(),
            initial_size: [1200, 900],
            maximized_size: [1600, 1000],
            scale: 1.0,
            refresh_hz: DEFAULT_REFRESH_HZ,
            initial_time_ns: DEFAULT_INITIAL_TIME_NS,
            presentation_mode: PresentationMode::Auto,
            surface_format: wgpu::TextureFormat::Bgra8Unorm,
            form_factor: ctk_runtime::platform::FormFactor::Desktop,
            stepped: false,
            composed_chrome: false,
        }
    }
}

impl HeadlessWindowConfig {
    pub fn with_initial_size(mut self, size: [u32; 2]) -> Self {
        self.initial_size = size;
        self
    }

    pub fn with_maximized_size(mut self, size: [u32; 2]) -> Self {
        self.maximized_size = size;
        self
    }

    pub fn with_scale(mut self, scale: f64) -> Self {
        self.scale = scale;
        self
    }

    pub fn with_refresh_hz(mut self, refresh_hz: f64) -> Self {
        self.refresh_hz = refresh_hz;
        self
    }

    pub fn with_composed_chrome(mut self, composed_chrome: bool) -> Self {
        self.composed_chrome = composed_chrome;
        self
    }

    pub fn with_form_factor(mut self, form_factor: ctk_runtime::platform::FormFactor) -> Self {
        self.form_factor = form_factor;
        self
    }

    pub fn with_presentation_mode(mut self, mode: PresentationMode) -> Self {
        self.presentation_mode = mode;
        self
    }

    pub fn with_stepped_loops(mut self) -> Self {
        self.stepped = true;
        self
    }

    pub(crate) fn clamped_scale(&self) -> f64 {
        if self.scale.is_finite() && self.scale > 0.0 {
            self.scale
        } else {
            1.0
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ActivePopupState {
    pub(crate) origin: [f32; 2],
    pub(crate) generation: u64,
    pub(crate) logical_size: [u32; 2],
    pub(crate) opened_input_ns: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct HeadlessWindowState {
    pub(crate) logical_size: [u32; 2],
    unmaximized_size: [u32; 2],
    maximized_size: [u32; 2],
    pub(crate) scale: f64,
    pub(crate) maximized: bool,
    fullscreen_restore: Option<([u32; 2], bool)>,
    pub(crate) activated: bool,
    pub(crate) configured: bool,
    pub(crate) closed: bool,
    configure_serial: u32,
    active_menu: Option<ActivePopupState>,
    active_tooltip: Option<ActivePopupState>,
    pub(crate) ime_state: ImeState,
    pub(crate) cursor: CursorIcon,
    pub(crate) insets: WindowInsets,
    pub(crate) rotation: DisplayRotation,
}

impl HeadlessWindowState {
    pub(crate) fn new(config: &HeadlessWindowConfig) -> Self {
        let size = [config.initial_size[0].max(280), config.initial_size[1].max(280)];
        Self {
            logical_size: size,
            unmaximized_size: size,
            maximized_size: [
                config.maximized_size[0].max(280),
                config.maximized_size[1].max(280),
            ],
            scale: config.clamped_scale(),
            maximized: false,
            fullscreen_restore: None,
            activated: false,
            configured: false,
            closed: false,
            configure_serial: 0,
            active_menu: None,
            active_tooltip: None,
            ime_state: ImeState::default(),
            cursor: CursorIcon::Default,
            insets: WindowInsets::default(),
            rotation: DisplayRotation::R0,
        }
    }

    pub(crate) fn next_serial(&mut self) -> u32 {
        self.configure_serial = self.configure_serial.wrapping_add(1).max(1);
        self.configure_serial
    }

    pub(crate) fn apply_configure(
        &mut self,
        logical_size: [u32; 2],
        scale: f64,
        maximized: bool,
        activated: bool,
    ) -> bool {
        let focus_changed = self.activated != activated;
        self.logical_size = [logical_size[0].max(280), logical_size[1].max(280)];
        if scale.is_finite() && scale > 0.0 {
            self.scale = scale;
        }
        self.maximized = maximized;
        self.activated = activated;
        self.configured = true;
        focus_changed
    }

    pub(crate) fn maximize(&mut self) -> u32 {
        if !self.maximized {
            self.unmaximized_size = self.logical_size;
        }
        let target = self.maximized_size;
        self.apply_configure(target, self.scale, true, self.activated);
        self.next_serial()
    }

    pub(crate) fn unmaximize(&mut self) -> u32 {
        let target = self.unmaximized_size;
        self.apply_configure(target, self.scale, false, self.activated);
        self.next_serial()
    }

    pub(crate) fn fullscreen(&self) -> bool { self.fullscreen_restore.is_some() }

    pub(crate) fn set_fullscreen(&mut self, fullscreen: bool) -> u32 {
        if fullscreen && !self.fullscreen() {
            self.fullscreen_restore = Some((self.logical_size, self.maximized));
            self.apply_configure(self.maximized_size, self.scale, false, self.activated);
        } else if !fullscreen && let Some((size, maximized)) = self.fullscreen_restore.take() {
            self.apply_configure(size, self.scale, maximized, self.activated);
        }
        self.next_serial()
    }

    pub(crate) fn popup(&self, slot: PopupSlot) -> Option<ActivePopupState> {
        match slot {
            PopupSlot::Menu => self.active_menu,
            PopupSlot::Tooltip => self.active_tooltip,
        }
    }

    pub(crate) fn popup_mut(&mut self, slot: PopupSlot) -> &mut Option<ActivePopupState> {
        match slot {
            PopupSlot::Menu => &mut self.active_menu,
            PopupSlot::Tooltip => &mut self.active_tooltip,
        }
    }

    pub(crate) fn open_popup(
        &mut self,
        slot: PopupSlot,
        generation: u64,
        origin: [f32; 2],
        logical_size: [u32; 2],
        opened_input_ns: u64,
    ) -> (Vec<(PopupSlot, u64)>, u32, [u32; 2]) {
        let mut closed = Vec::new();
        if slot == PopupSlot::Menu && let Some(prev) = self.active_tooltip.take() {
            closed.push((PopupSlot::Tooltip, prev.generation));
        }
        if let Some(prev) = self.popup_mut(slot).take()
            && prev.generation != generation
        {
            closed.push((slot, prev.generation));
        }
        let size = [logical_size[0].max(1), logical_size[1].max(1)];
        *self.popup_mut(slot) = Some(ActivePopupState {
            origin, generation,
            logical_size: size,
            opened_input_ns,
        });
        let serial = self.next_serial();
        (closed, serial, size)
    }

    pub(crate) fn close_popup(&mut self, slot: PopupSlot) -> Option<ActivePopupState> {
        self.popup_mut(slot).take()
    }

    pub(crate) fn close_all_popups(&mut self) -> Vec<(PopupSlot, ActivePopupState)> {
        let mut closed = Vec::new();
        if let Some(tip) = self.active_tooltip.take() {
            closed.push((PopupSlot::Tooltip, tip));
        }
        if let Some(menu) = self.active_menu.take() {
            closed.push((PopupSlot::Menu, menu));
        }
        closed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fullscreen_restores_floating_and_maximized_geometry() {
        let config = HeadlessWindowConfig::default().with_initial_size([1100, 800]).with_maximized_size([1800, 1000]);
        let mut window = HeadlessWindowState::new(&config);
        window.set_fullscreen(true);
        assert!(window.fullscreen());
        assert!(!window.maximized);
        assert_eq!(window.logical_size, [1800, 1000]);
        window.set_fullscreen(true);
        window.set_fullscreen(false);
        assert!(!window.fullscreen());
        assert!(!window.maximized);
        assert_eq!(window.logical_size, [1100, 800]);

        window.maximize();
        window.set_fullscreen(true);
        assert!(window.fullscreen());
        assert!(!window.maximized);
        window.set_fullscreen(false);
        assert!(!window.fullscreen());
        assert!(window.maximized);
        assert_eq!(window.logical_size, [1800, 1000]);
        window.unmaximize();
        assert_eq!(window.logical_size, [1100, 800]);
    }
}
