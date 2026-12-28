use crate::shell::WindowState;
use crate::layers::LayerTree;
use ctk::{DisplayDensity, DoubleClickPolicy};
#[cfg(target_os = "macos")]
use ctk_runtime::lifecycle::Lifecycle;
use ctk_runtime::services::{Completion, FileChoice, FileChooserRequest};
#[cfg(target_os = "ios")]
use ctk_runtime::services::PhotoRepresentationPicker;
use ctk_runtime::state::ShellCmd;
use ctk_scene::CursorIcon;
use objc2::rc::Retained;
use objc2_quartz_core::CADisplayLink;
use std::rc::Rc;

pub(crate) trait NativeWindow {
    fn layers(&self) -> &LayerTree;
    #[cfg(target_os = "ios")]
    fn refresh_canvas(&self) -> bool;
    fn logical_size(&self) -> [f64; 2];
    fn scale(&self) -> f64;
    fn window_state(&self) -> WindowState;
    fn double_click(&self) -> DoubleClickPolicy {
        DoubleClickPolicy::default()
    }
    fn display_density(&self) -> DisplayDensity {
        DisplayDensity::DEFAULT
    }
    fn apply(&self, command: &ShellCmd);
    fn set_cursor(&self, icon: CursorIcon);
    fn set_titlebar_band(&self, band: f32);
    fn start_move(&self);
    fn close(&self);
    fn text_input_will_change(&self, _text_changed: bool) {}
    fn text_input_changed(&self, keyboard: Option<ctk_runtime::ime::KeyboardRequest>, reset: bool, document_changed: bool, text_changed: bool);
    fn accessibility_view(&self) -> *mut std::ffi::c_void;
    fn choose_files(&self, request: FileChooserRequest, done: Completion<FileChoice>);
    #[cfg(target_os = "ios")]
    fn choose_photos(&self, pick: PhotoRepresentationPicker, done: Completion<FileChoice>);
    fn share_files(&self, paths: Vec<std::path::PathBuf>, done: Completion<()>);
    fn display_sample(&self) -> crate::display::DisplaySample;
    #[cfg(target_os = "macos")]
    fn lifecycle(&self) -> Lifecycle;
}

pub(crate) struct OpenedWindow {
    pub(crate) native: Rc<dyn NativeWindow>,
    pub(crate) link: Option<Retained<CADisplayLink>>,
    pub(crate) screen_extent: Option<[u32; 2]>,
    pub(crate) screen_ppi: Option<f32>,
    pub(crate) form_factor: ctk_runtime::platform::FormFactor,
}

#[cfg(target_os = "macos")]
pub(crate) use crate::appkit::open_window;
#[cfg(target_os = "ios")]
pub(crate) use crate::uikit::open_window;
