pub use layer_linux_common::render_thread::*;

use gtk::prelude::*;
use std::sync::{Arc, OnceLock};

#[cfg(test)]
mod tests;

struct NativeParent {
    _window: crate::window::Window,
    _surface: gtk::gdk::Surface,
    _owner: crate::retirement::Owner,
    _hold: Option<gtk::gio::ApplicationHoldGuard>,
}

struct GtkWake {
    area: gtk::glib::SendWeakRef<gtk::Picture>,
    context: gtk::glib::MainContext,
    status: OnceLock<Arc<ChromeStatus>>,
}

impl GtkWake {
    fn new(area: &gtk::Picture) -> Arc<Self> {
        Arc::new(Self {
            area: area.downgrade().into(),
            context: gtk::glib::MainContext::ref_thread_default(),
            status: OnceLock::new(),
        })
    }

    fn activate(&self, action: &'static str, owner: Option<u64>) {
        let area = self.area.clone();
        let status = self.status.get().cloned();
        let source = gtk::glib::idle_source_new(None, gtk::glib::Priority::HIGH_IDLE, move || {
            if status.as_ref().is_some_and(|status| !status.accepting()) {
                return gtk::glib::ControlFlow::Break;
            }
            if let Some(area) = area.upgrade() {
                let parameter = owner.map(|owner| gtk::glib::variant::ToVariant::to_variant(&owner));
                let _ = area.activate_action(action, parameter.as_ref());
            }
            gtk::glib::ControlFlow::Break
        });
        source.attach(Some(&self.context));
    }
}

impl WakeHost for GtkWake {
    fn wake_canvas(&self) {
        self.activate("canvas.wake", None);
    }

    fn chrome_ready(&self, owner: u64) {
        self.activate("canvas.chrome", Some(owner));
    }

    fn brush_stamp(&self, owner: u64) {
        self.activate("canvas.brush-stamp", Some(owner));
    }

    fn request_parent_commit(&self) {
        let area = self.area.clone();
        let status = self.status.get().cloned();
        let source = gtk::glib::idle_source_new(None, gtk::glib::Priority::DEFAULT_IDLE, move || {
            if status.as_ref().is_some_and(|status| !status.accepting()) {
                return gtk::glib::ControlFlow::Break;
            }
            if let Some(area) = area.upgrade() {
                crate::wayland::request_parent_commit(&area);
            }
            gtk::glib::ControlFlow::Break
        });
        source.attach(Some(&self.context));
    }

    fn schedule_local(&self, work: Box<dyn FnOnce() + Send>) {
        self.context.invoke(work);
    }
}

pub(crate) fn new(
    area: &gtk::Picture,
    color: layer_core::color::DocumentColor,
    localization: Arc<layer_ui::Localizer>,
    transition: Option<CanvasTransition>,
) -> Result<RenderWorker, String> {
    let window = area
        .root()
        .and_downcast::<crate::window::Window>()
        .ok_or("The canvas has no window")?;
    let surface = window
        .surface()
        .ok_or("The canvas window has no native surface")?;
    let parent = crate::wayland::parent_from_gdk(&surface)?;
    let lease = NativeParent {
        _owner: window.renderer_owner()?,
        _hold: window.application().map(|app| app.hold()),
        _window: window,
        _surface: surface,
    };
    let wake = GtkWake::new(area);
    let platform = layer_linux_common::canvas::platform();
    let worker = RenderWorker::new_with_host(
        &ctk_loop::ThreadLoopHost::with_condvars(Arc::new(platform.monotonic_ns)),
        ctk_loop::LoopStage(0),
        platform,
        parent,
        Some(Box::new(lease)),
        wake.clone(),
        color,
        localization,
        transition,
        None,
    )?;
    let _ = wake.status.set(worker.chrome_status().clone());
    Ok(worker)
}
