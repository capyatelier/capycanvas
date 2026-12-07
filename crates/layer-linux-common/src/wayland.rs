//! Our child surface only. GTK retains its connection, parent, input and chrome.
mod color;
mod device;
mod feedback;
mod hdr;
pub use layer_canvas_host::{
    frame_clock::FrameClock,
    pacing::{
        CanvasDeadlinePlan, canvas_deadline_aligned, clamp_deadline_not_before,
        plan_canvas_deadline, should_expedite_pen_down, stroke_rearm_not_before,
    },
    surface::{CanvasParent, CanvasSurface, Geometry, LaunchCompletion, OutputScale},
};
use layer_canvas_host::pacing::FrameFeedback;
use std::{
    ptr::NonNull,
    sync::Arc,
};
use wayland_client::{
    Connection, Dispatch, EventQueue, Proxy, QueueHandle,
    backend::{Backend, ObjectId},
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_callback, wl_compositor, wl_region, wl_registry, wl_subcompositor, wl_subsurface, wl_surface,
    },
};
use wayland_protocols::wp::presentation_time::client::{wp_presentation, wp_presentation_feedback};
use wayland_protocols::wp::viewporter::client::{wp_viewport, wp_viewporter};

#[derive(Clone, Copy)]
pub struct Parent {
    display: usize,
    surface: usize,
    window: bool,
}

impl Parent {
    pub fn from_raw(display: usize, surface: usize) -> Result<Self, String> {
        if display == 0 || surface == 0 {
            return Err("Wayland handles unavailable".into());
        }
        Ok(Self { display, surface, window: false })
    }
    pub fn window(display: usize, surface: usize) -> Result<Self, String> {
        Ok(Self { window: true, ..Self::from_raw(display, surface)? })
    }
    pub fn display_ptr(self) -> usize { self.display }
    pub fn surface_ptr(self) -> usize { self.surface }
}

impl CanvasParent for Parent {
    fn create_surface(&self, clock: Arc<FrameClock>) -> Result<Box<dyn CanvasSurface>, String> {
        Ok(Box::new(Child::new(*self, clock)?))
    }
}

fn clamped_corner_radius(size: [i32; 2], corner_radius: f32) -> i32 {
    if corner_radius.is_finite() && corner_radius > 0.0 {
        (corner_radius.ceil() as i32).clamp(0, (size[0] / 2).min(size[1] / 2))
    } else {
        0
    }
}

pub fn opaque_region_rects(size: [i32; 2], corner_radius: f32) -> Vec<[i32; 4]> {
    let [w, h] = size;
    if w <= 0 || h <= 0 {
        return Vec::new();
    }
    let r = clamped_corner_radius(size, corner_radius);
    if r == 0 {
        return vec![[0, 0, w, h]];
    }
    let mut rects = Vec::with_capacity(2);
    if w > 2 * r {
        rects.push([r, 0, w - 2 * r, h]);
    }
    if h > 2 * r {
        rects.push([0, r, w, h - 2 * r]);
    }
    rects
}

pub struct Child {
    pub surface: wl_surface::WlSurface,
    parent: wl_surface::WlSurface,
    subsurface: Option<wl_subsurface::WlSubsurface>,
    compositor: Option<wl_compositor::WlCompositor>,
    connection: Connection,
    events: EventQueue<Events>,
    state: Events,
    geometry: Option<Geometry>,
    logical_extent: Option<[i32; 2]>,
    opaque_state: Option<([i32; 2], i32)>,
    viewporter: Option<wp_viewporter::WpViewporter>,
    viewport: Option<wp_viewport::WpViewport>,
    viewport_crop: Option<([u32; 2], [i32; 2])>,
    presentation: Option<wp_presentation::WpPresentation>,
    color: Option<color::ColorSurface>,
    dmabuf: Option<device::dmabuf::ZwpLinuxDmabufV1>,
}

#[derive(Default)]
struct Events {
    color: color::State,
    hdr: hdr::HdrState,
    display: feedback::DisplayFeedback,
    compositor_device: Option<Vec<u8>>,
    clock: Arc<FrameClock>,
    monotonic: bool,
    feedback_pending: usize,
    initial_applied: bool,
    #[cfg(any(test, feature = "test-support"))]
    camera_feedback: Vec<layer_canvas_host::surface::CameraFeedbackSample>,
    #[cfg(any(test, feature = "test-support"))]
    next_camera_feedback: u64,
    #[cfg(any(test, feature = "test-support"))]
    presented: Vec<[u64; 4]>,
}

impl Child {
    pub fn set_clock(&mut self, clock: Arc<FrameClock>) { self.state.clock = clock; }
    pub fn new(parent: Parent, clock: Arc<FrameClock>) -> Result<Self, String> {
        // The system backend creates its OWN queue on the borrowed display.
        // Neither this backend nor Vulkan dispatches GTK's event queue.
        let backend = unsafe { Backend::from_foreign_display(parent.display as *mut _) };
        let connection = Connection::from_backend(backend);
        let (globals, events) = registry_queue_init::<Events>(&connection).map_err(error)?;
        let qh = events.handle();
        let compositor: wl_compositor::WlCompositor =
            globals.bind(&qh, 4..=4, ()).map_err(error)?;
        let window = parent.window;
        let parent = unsafe {
            ObjectId::from_ptr(wl_surface::WlSurface::interface(), parent.surface as *mut _)
        }
        .map_err(error)?;
        let parent = wl_surface::WlSurface::from_id(&connection, parent).map_err(error)?;
        let (surface, subsurface) = if window {
            (parent.clone(), None)
        } else {
            let subcompositor: wl_subcompositor::WlSubcompositor =
                globals.bind(&qh, 1..=1, ()).map_err(error)?;
            let surface = compositor.create_surface(&qh, ());
            let region = compositor.create_region(&qh, ());
            surface.set_input_region(Some(&region));
            region.destroy();
            let subsurface = subcompositor.get_subsurface(&surface, &parent, &qh, ());
            subsurface.place_below(&parent);
            subsurface.set_desync();
            subcompositor.destroy();
            (surface, Some(subsurface))
        };
        let compositor = window.then_some(compositor);
        let viewporter: Option<wp_viewporter::WpViewporter> = if window {
            globals.bind(&qh, 1..=1, ()).ok()
        } else {
            None
        };
        let viewport = viewporter.as_ref().map(|vp| vp.get_viewport(&surface, &qh, ()));
        let presentation = globals.bind(&qh, 1..=1, ()).ok();
        let color = color::ColorSurface::bind(&globals, &qh);
        let dmabuf = globals.bind(&qh, 4..=5, ()).ok();
        Ok(Self {
            surface,
            parent,
            subsurface,
            compositor,
            connection,
            events,
            state: Events {
                clock,
                ..Default::default()
            },
            geometry: None,
            logical_extent: None,
            opaque_state: None,
            viewporter,
            viewport,
            viewport_crop: None,
            presentation,
            color,
            dmabuf,
        })
    }

    pub fn target(&self) -> wgpu::SurfaceTargetUnsafe {
        use raw_window_handle::*;
        wgpu::SurfaceTargetUnsafe::RawHandle {
            raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
                NonNull::new(self.connection.backend().display_ptr().cast()).unwrap(),
            ))),
            raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(
                NonNull::new(self.surface.id().as_ptr().cast()).unwrap(),
            )),
        }
    }

    pub fn has_viewport(&self) -> bool {
        self.viewport.is_some()
    }

    fn sync_opaque_region(&mut self, logical: [i32; 2], corner_radius: f32) {
        let Some(compositor) = &self.compositor else {
            return;
        };
        let r = clamped_corner_radius(logical, corner_radius);
        if self.opaque_state == Some((logical, r)) {
            return;
        }
        let region = compositor.create_region(&self.events.handle(), ());
        for [x, y, rw, rh] in opaque_region_rects(logical, corner_radius) {
            region.add(x, y, rw, rh);
        }
        self.surface.set_opaque_region(Some(&region));
        region.destroy();
        self.opaque_state = Some((logical, r));
    }

    pub fn set_viewport_crop(&mut self, physical: [u32; 2], scale: OutputScale) {
        let logical = scale.logical_extent(physical);
        self.logical_extent = Some(logical);
        let corner_radius = self.geometry.map_or(0.0, |g| g.corner_radius);
        self.sync_opaque_region(logical, corner_radius);
        let Some(viewport) = &self.viewport else {
            return;
        };
        let key = (physical, logical);
        if self.viewport_crop == Some(key) {
            return;
        }
        viewport.set_source(0.0, 0.0, physical[0].max(1) as f64, physical[1].max(1) as f64);
        viewport.set_destination(logical[0], logical[1]);
        self.viewport_crop = Some(key);
        let _ = self.connection.flush();
    }

    pub fn geometry(&mut self, geometry: Geometry) -> bool {
        if self.geometry != Some(geometry) {
            if let Some(subsurface) = &self.subsurface {
                subsurface.set_position(geometry.position[0], geometry.position[1]);
            }
            if self.viewport.is_none() {
                self.surface.set_buffer_scale(geometry.scale.factor().round().max(1.) as i32);
            }
            self.geometry = Some(geometry);
            if let Some(logical) = self.logical_extent {
                self.sync_opaque_region(logical, geometry.corner_radius);
            }
            return true;
        }
        false
    }

    pub fn synchronize(&mut self, synchronized: bool) -> Result<(), String> {
        match &self.subsurface {
            Some(subsurface) if synchronized => subsurface.set_sync(),
            Some(subsurface) => subsurface.set_desync(),
            None => (),
        }
        self.connection.flush().map_err(error)
    }

    pub fn dispatch(&mut self) -> Result<(), String> {
        // GTK/Vulkan read the shared socket. Dispatch only our pending events.
        self.events
            .dispatch_pending(&mut self.state)
            .map_err(error)?;
        self.poll_display_feedback();
        self.connection.flush().map_err(error)
    }

    pub fn feedback_pending(&self) -> bool {
        self.state.feedback_pending != 0
    }
    pub fn observe_draw_work(&self, elapsed_ns: u64) {
        self.state.clock.observe_draw_work(elapsed_ns);
    }

    pub fn launch_frame(&self, completion: Arc<LaunchCompletion>) {
        self.parent.frame(&self.events.handle(), LaunchFrame(completion));
    }
    pub fn feedback(&mut self, id: u64, frame: FrameFeedback) {
        if let Some(presentation) = &self.presentation {
            self.state.feedback_pending += 1;
            presentation.feedback(&self.surface, &self.events.handle(), Presentation { id, frame });
        }
    }
    pub fn initial_commit(&self) {
        self.parent.frame(&self.events.handle(), ());
    }
    pub fn take_initial_commit(&mut self) -> bool {
        std::mem::take(&mut self.state.initial_applied)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn feedback_camera(&mut self, id: u64, frame: FrameFeedback, matrix: [f32; 6], revision: u64, chrome_revision: u64, queued_frames_at_chrome_admission: Option<usize>) {
        let id = if id == 0 {
            self.state.next_camera_feedback += 1;
            (1_u64 << 63) | self.state.next_camera_feedback
        } else { id };
        self.state.camera_feedback.push((id, matrix, revision, chrome_revision, queued_frames_at_chrome_admission));
        self.feedback(id, frame);
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn take_camera_feedback(&mut self) -> Vec<layer_canvas_host::surface::CameraFeedbackSample> {
        std::mem::take(&mut self.state.camera_feedback)
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn take_presented(&mut self) -> Vec<[u64; 4]> {
        std::mem::take(&mut self.state.presented)
    }
}

impl CanvasSurface for Child {
    fn compositor_gpu(&mut self) -> Result<Option<String>, String> { Child::compositor_gpu(self) }
    fn target(&self) -> wgpu::SurfaceTargetUnsafe { Child::target(self) }
    fn describe_hdr(&mut self) -> Result<Option<layer_render_wgpu::SdrSurfaceColor>, String> { Child::describe_hdr(self) }
    fn compositor_describes_wide_color(&mut self) -> Result<bool, String> { Child::compositor_describes_wide_color(self) }
    fn describe_sdr(&mut self) -> Result<crate::display_color::ViewColor, String> { Child::describe_sdr(self) }
    fn dispatch(&mut self) -> Result<(), String> { Child::dispatch(self) }
    fn take_initial_commit(&mut self) -> bool { Child::take_initial_commit(self) }
    fn synchronize(&mut self, synchronized: bool) -> Result<(), String> { Child::synchronize(self, synchronized) }
    fn screen_color(&self) -> (u64, layer_color::screen::ScreenColor) { Child::screen_color(self) }
    #[cfg(any(test, feature = "test-support"))]
    fn take_presented(&mut self) -> Vec<[u64; 4]> { Child::take_presented(self) }
    #[cfg(any(test, feature = "test-support"))]
    fn take_camera_feedback(&mut self) -> Vec<(u64, [f32; 6], u64, u64, Option<usize>)> { Child::take_camera_feedback(self) }
    fn feedback_pending(&self) -> bool { Child::feedback_pending(self) }
    fn watching_display(&self) -> bool { Child::watching_display(self) }
    fn observe_draw_work(&self, elapsed_ns: u64) { Child::observe_draw_work(self, elapsed_ns) }
    fn set_clock(&mut self, clock: Arc<FrameClock>) { Child::set_clock(self, clock) }
    fn has_viewport(&self) -> bool { Child::has_viewport(self) }
    fn geometry(&mut self, geometry: Geometry) -> bool { Child::geometry(self, geometry) }
    fn initial_commit(&self) { Child::initial_commit(self) }
    fn launch_frame(&self, completion: Arc<LaunchCompletion>) { Child::launch_frame(self, completion) }
    fn feedback(&mut self, id: u64, frame: FrameFeedback) { Child::feedback(self, id, frame) }
    #[cfg(any(test, feature = "test-support"))]
    fn feedback_camera(&mut self, id: u64, frame: FrameFeedback, matrix: [f32; 6], revision: u64, chrome_revision: u64, queued_frames_at_chrome_admission: Option<usize>) {
        Child::feedback_camera(self, id, frame, matrix, revision, chrome_revision, queued_frames_at_chrome_admission)
    }
    fn set_viewport_crop(&mut self, physical: [u32; 2], scale: OutputScale) { Child::set_viewport_crop(self, physical, scale) }
}

struct Presentation {
    #[cfg_attr(not(any(test, feature = "test-support")), allow(dead_code))]
    id: u64,
    frame: FrameFeedback,
}
struct LaunchFrame(Arc<LaunchCompletion>);
impl Dispatch<wl_callback::WlCallback, LaunchFrame> for Events {
    fn event(_: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event,
        frame: &LaunchFrame, _: &Connection, _: &QueueHandle<Self>) {
        if matches!(event, wl_callback::Event::Done {..}) {
            frame.0.parent_committed();
        }
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for Events {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event,
        _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if matches!(event, wl_callback::Event::Done {..}) { state.initial_applied = true; }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        // The caller drops the Vulkan surface/swapchain BEFORE this object.
        self.color.take();
        if let Some(dmabuf) = self.dmabuf.take() {
            dmabuf.destroy();
        }
        if let Some(viewport) = self.viewport.take() {
            viewport.destroy();
        }
        if let Some(viewporter) = self.viewporter.take() {
            viewporter.destroy();
        }
        if let Some(subsurface) = self.subsurface.take() {
            subsurface.destroy();
            self.surface.destroy();
        }
        if let Some(presentation) = &self.presentation {
            presentation.destroy();
        }
        let _ = self.connection.flush();
    }
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Events {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
wayland_client::delegate_noop!(Events: ignore wl_compositor::WlCompositor);
wayland_client::delegate_noop!(Events: ignore wl_subcompositor::WlSubcompositor);
wayland_client::delegate_noop!(Events: ignore wl_subsurface::WlSubsurface);
wayland_client::delegate_noop!(Events: ignore wl_surface::WlSurface);
wayland_client::delegate_noop!(Events: ignore wl_region::WlRegion);
wayland_client::delegate_noop!(Events: ignore wp_viewporter::WpViewporter);
wayland_client::delegate_noop!(Events: ignore wp_viewport::WpViewport);
impl Dispatch<wp_presentation::WpPresentation, ()> for Events {
    fn event(
        state: &mut Self,
        _: &wp_presentation::WpPresentation,
        event: wp_presentation::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation::Event::ClockId { clk_id } = event {
            state.monotonic = clk_id == libc::CLOCK_MONOTONIC as u32;
        }
    }
}
impl Dispatch<wp_presentation_feedback::WpPresentationFeedback, Presentation> for Events {
    fn event(
        state: &mut Self,
        _: &wp_presentation_feedback::WpPresentationFeedback,
        event: wp_presentation_feedback::Event,
        data: &Presentation,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_presentation_feedback::Event::Presented {
            tv_sec_hi,
            tv_sec_lo,
            tv_nsec,
            refresh,
            ..
        } = event
        {
            state.feedback_pending -= 1;
            let time = ((u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo)) * 1_000_000_000
                + u64::from(tv_nsec);
            if state.monotonic {
                state.clock.presented(time, u64::from(refresh), &data.frame);
            }
            #[cfg(any(test, feature = "test-support"))]
            state.presented.push([data.id, time, u64::from(refresh), 1]);
        } else if matches!(event, wp_presentation_feedback::Event::Discarded) {
            state.feedback_pending -= 1;
            if state.monotonic {
                state.clock.discarded(&data.frame);
            }
            #[cfg(any(test, feature = "test-support"))]
            state.presented.push([data.id, 0, 0, 0]);
        }
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    use std::{io::Read, os::unix::net::UnixStream};

    wayland_client::delegate_noop!(Events: ignore wl_registry::WlRegistry);

    #[test]
    fn initial_and_launch_completion_follow_the_parent_even_when_the_child_is_occluded() {
        let (client, mut server) = UnixStream::pair().unwrap();
        server.set_read_timeout(Some(std::time::Duration::from_secs(1))).unwrap();
        let connection = Connection::from_socket(client).unwrap();
        let events = connection.new_event_queue::<Events>();
        let handle = events.handle();
        let registry = connection.display().get_registry(&handle, ());
        let compositor = registry.bind::<wl_compositor::WlCompositor, _, _>(1, 4, &handle, ());
        let subcompositor = registry.bind::<wl_subcompositor::WlSubcompositor, _, _>(2, 1, &handle, ());
        let parent = compositor.create_surface(&handle, ());
        let surface = compositor.create_surface(&handle, ());
        let parent_id = parent.id().protocol_id();
        let child_id = surface.id().protocol_id();
        let subsurface = subcompositor.get_subsurface(&surface, &parent, &handle, ());
        let child = Child {surface, parent, subsurface: Some(subsurface), compositor: None, connection, events,
            state: Events::default(), geometry: None, logical_extent: None, opaque_state: None,
            presentation: None, color: None, dmabuf: None,
            viewporter: None, viewport: None, viewport_crop: None};
        child.initial_commit();
        child.launch_frame(Arc::default());
        child.connection.flush().unwrap();
        let mut targets = Vec::new();
        while targets.len() < 2 {
            let mut header = [0; 8];
            server.read_exact(&mut header).unwrap();
            let target = u32::from_ne_bytes(header[..4].try_into().unwrap());
            let message = u32::from_ne_bytes(header[4..].try_into().unwrap());
            let size = (message >> 16) as usize;
            assert!(size >= 8);
            server.read_exact(&mut vec![0; size - 8]).unwrap();
            if (target == parent_id || target == child_id) && message & 0xffff == 3 {
                targets.push(target);
            }
        }
        assert_eq!(targets, [parent_id, parent_id]);
    }

    #[test]
    fn opaque_region_excludes_four_corner_boxes_when_floating_and_is_full_when_square() {
        assert_eq!(opaque_region_rects([1200, 800], 0.0), vec![[0, 0, 1200, 800]]);
        assert_eq!(opaque_region_rects([0, 800], 15.0), Vec::<[i32; 4]>::new());

        let rects = opaque_region_rects([1200, 800], 15.0);
        assert_eq!(rects, vec![[15, 0, 1170, 800], [0, 15, 1200, 770]]);

        let contains = |x: i32, y: i32| {
            rects
                .iter()
                .any(|&[rx, ry, rw, rh]| x >= rx && x < rx + rw && y >= ry && y < ry + rh)
        };
        assert!(!contains(0, 0));
        assert!(!contains(14, 14));
        assert!(!contains(1199, 0));
        assert!(!contains(1185, 14));
        assert!(!contains(0, 799));
        assert!(!contains(14, 785));
        assert!(!contains(1199, 799));
        assert!(!contains(1185, 785));

        assert!(contains(15, 0));
        assert!(contains(0, 15));
        assert!(contains(600, 400));
        assert!(contains(1184, 799));
        assert!(contains(1199, 784));

        assert_eq!(
            opaque_region_rects([1200, 800], 15.2),
            vec![[16, 0, 1168, 800], [0, 16, 1200, 768]]
        );
        assert_eq!(opaque_region_rects([20, 20], 15.0), Vec::<[i32; 4]>::new());
    }

    #[test]
    fn default_parent_does_not_manage_opaque_region_on_viewport_crop() {
        assert!(!Parent::from_raw(1, 2).unwrap().window);
        assert!(Parent::window(1, 2).unwrap().window);
        assert!(Parent::window(0, 2).is_err());

        let (client, _server) = UnixStream::pair().unwrap();
        let connection = Connection::from_socket(client).unwrap();
        let events = connection.new_event_queue::<Events>();
        let handle = events.handle();
        let registry = connection.display().get_registry(&handle, ());
        let compositor = registry.bind::<wl_compositor::WlCompositor, _, _>(1, 4, &handle, ());
        let subcompositor = registry.bind::<wl_subcompositor::WlSubcompositor, _, _>(2, 1, &handle, ());
        let parent_surf = compositor.create_surface(&handle, ());
        let surface = compositor.create_surface(&handle, ());
        let subsurface = subcompositor.get_subsurface(&surface, &parent_surf, &handle, ());
        let mut child = Child {
            surface,
            parent: parent_surf,
            subsurface: Some(subsurface),
            compositor: None,
            connection,
            events,
            state: Events::default(),
            geometry: None,
            logical_extent: None,
            opaque_state: None,
            presentation: None,
            color: None,
            dmabuf: None,
            viewporter: None,
            viewport: None,
            viewport_crop: None,
        };
        child.set_viewport_crop([1200, 800], OutputScale::ONE);
        assert_eq!(child.opaque_state, None);
    }

    type Request = (u32, u32, Vec<u32>);

    fn serve_one_compositor(mut socket: UnixStream) -> (Vec<u32>, Vec<Request>) {
        use std::io::Write;
        let mut reader = socket.try_clone().unwrap();
        let mut send = |object: u32, opcode: u32, args: &[u32]| {
            let words = [&[object, (((args.len() as u32 + 2) * 4) << 16) | opcode][..], args].concat();
            socket.write_all(&words.iter().flat_map(|word| word.to_ne_bytes()).collect::<Vec<_>>()).unwrap();
        };
        let compositor_global = [1, 14, u32::from_ne_bytes(*b"wl_c"), u32::from_ne_bytes(*b"ompo"),
            u32::from_ne_bytes(*b"sito"), u32::from_ne_bytes(*b"r\0\0\0"), 4];
        let (mut registries, mut compositors, mut requests) = (Vec::new(), Vec::new(), Vec::new());
        let mut header = [0; 8];
        while reader.read_exact(&mut header).is_ok() {
            let object = u32::from_ne_bytes(header[..4].try_into().unwrap());
            let message = u32::from_ne_bytes(header[4..].try_into().unwrap());
            let mut body = vec![0; (message >> 16) as usize - 8];
            reader.read_exact(&mut body).unwrap();
            let args: Vec<u32> = body.chunks(4).map(|word| u32::from_ne_bytes(word.try_into().unwrap())).collect();
            match (object, message & 0xffff) {
                (1, 0) => {
                    send(args[0], 0, &[1]);
                    send(1, 1, &[args[0]]);
                }
                (1, 1) => {
                    registries.push(args[0]);
                    send(args[0], 0, &compositor_global);
                }
                (registry, 0) if registries.contains(&registry) => compositors.push(*args.last().unwrap()),
                _ => requests.push((object, message & 0xffff, args)),
            }
        }
        (compositors, requests)
    }

    #[test]
    fn a_window_canvas_presents_on_the_window_surface_and_leaves_it_to_the_window() {
        let (client, server) = UnixStream::pair().unwrap();
        let server = std::thread::spawn(move || serve_one_compositor(server));
        let connection = Connection::from_socket(client).unwrap();
        let (globals, events) = registry_queue_init::<Events>(&connection).unwrap();
        let compositor: wl_compositor::WlCompositor = globals.bind(&events.handle(), 4..=4, ()).unwrap();
        let window = compositor.create_surface(&events.handle(), ());
        let window_ptr = window.id().as_ptr() as usize;
        let child = Child::new(Parent::window(connection.backend().display_ptr() as usize, window_ptr).unwrap(), Arc::default()).unwrap();
        let wgpu::SurfaceTargetUnsafe::RawHandle { raw_window_handle: raw_window_handle::RawWindowHandle::Wayland(target), .. } = child.target()
        else { panic!("a Wayland surface target") };
        assert_eq!(target.surface.as_ptr() as usize, window_ptr);
        drop(child);
        connection.flush().unwrap();
        let window = window.id().protocol_id();
        drop((compositor, globals, events, connection));
        let (compositors, requests) = server.join().unwrap();
        let created = requests.iter().filter(|(object, opcode, _)| compositors.contains(object) && *opcode == 0).count();
        assert_eq!(created, 1, "the canvas presents on the window surface instead of a surface of its own");
        assert!(requests.iter().all(|(object, opcode, _)| *object != window || ![0, 5].contains(opcode)),
            "the canvas neither clears the window's input region nor destroys the window surface");
    }
}
