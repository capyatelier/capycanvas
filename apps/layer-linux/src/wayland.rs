pub(crate) mod backdrop;

pub use layer_linux_common::wayland::*;

use gtk::{gdk, glib::translate::*, prelude::*};

unsafe extern "C" {
    fn gdk_wayland_display_get_wl_display(display: *mut gdk::ffi::GdkDisplay) -> *mut libc::c_void;
    fn gdk_wayland_surface_get_wl_surface(surface: *mut gdk::ffi::GdkSurface) -> *mut libc::c_void;
    fn gdk_wayland_surface_force_next_commit(surface: *mut gdk::ffi::GdkSurface);
}

pub fn parent_from_gdk(surface: &gdk::Surface) -> Result<Parent, String> {
    if surface.type_().name() != "GdkWaylandToplevel" {
        return Err("The native GPU canvas requires a Wayland window".into());
    }
    let (display, surface) = unsafe {
        (
            gdk_wayland_display_get_wl_display(surface.display().to_glib_none().0) as usize,
            gdk_wayland_surface_get_wl_surface(surface.to_glib_none().0) as usize,
        )
    };
    Parent::from_raw(display, surface).map_err(|_| "GTK Wayland handles unavailable".into())
}

pub fn request_parent_commit(area: &gtk::Picture) {
    if let Some(surface) = area.native().and_then(|native| native.surface()) {
        unsafe { gdk_wayland_surface_force_next_commit(surface.to_glib_none().0) };
        surface.queue_render();
        area.queue_draw();
    }
}

pub fn geometry_of(area: &gtk::Picture) -> Geometry {
    let native = area.native().expect("realized canvas");
    let (dx, dy) = native.surface_transform();
    let root = native.dynamic_cast::<gtk::Widget>().expect("native widget");
    let bounds = area.compute_bounds(&root).expect("canvas in native window");
    let corner_radius = root
        .downcast_ref::<crate::window::Window>()
        .map_or(0., crate::window::Window::corner_radius);
    Geometry {
        epoch: 0,
        position: [
            (bounds.x() as f64 + dx).round() as i32,
            (bounds.y() as f64 + dy).round() as i32,
        ],
        scale: OutputScale::new(area.scale_factor()),
        corner_radius,
    }
}
