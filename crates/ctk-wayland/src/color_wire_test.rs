use super::*;
use ctk_runtime::platform::ChromeWorkingSpace::{Rec2100Pq, Srgb};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_feedback_v1 as feedback, wp_color_manager_v1 as manager,
    wp_image_description_info_v1 as info, wp_image_description_v1 as description,
};

struct IgnoreContent;
impl ContentEventSink for IgnoreContent {
    fn on_content_event(&self, _: RoutedContentEvent) {}
}

#[test]
fn preferred_color_changes_repaint_only_the_current_native_surface_on_v1_and_v3() {
    use manager::{Primaries as P, TransferFunction as T};

    for version in [1, 3] {
        let (client, socket) = UnixStream::pair().unwrap();
        let mut server = SeatServer::new(socket);
        server.color_version = Some(version);
        let shell = wire_shell(Connection::from_socket(client).unwrap(), Arc::new(IgnoreContent));
        let mut surfaces = Vec::new();
        let (mut xdg, mut toplevel) = (0, 0);
        while toplevel == 0 {
            let (object, opcode, args) = server.request();
            if object == server.globals[0] && opcode == wl_compositor::REQ_CREATE_SURFACE_OPCODE {
                surfaces.push(args[0]);
            } else if object == server.globals[1] && opcode == xdg_wm_base::REQ_GET_XDG_SURFACE_OPCODE {
                xdg = args[0];
            } else if object == xdg && opcode == xdg_surface::REQ_GET_TOPLEVEL_OPCODE {
                toplevel = args[0];
            }
        }
        let manager = server.globals[3];
        assert_ne!(manager, 0, "the live shell must subscribe to preferred color before presenting");
        let preferred = if version == 1 {
            feedback::REQ_GET_PREFERRED_OPCODE
        } else {
            server.event(manager, manager::EVT_SUPPORTED_INTENT_OPCODE, &[manager::RenderIntent::Perceptual as u32]);
            server.event(manager, manager::EVT_SUPPORTED_PRIMARIES_NAMED_OPCODE, &[P::Srgb as u32]);
            server.event(manager, manager::EVT_SUPPORTED_TF_NAMED_OPCODE, &[T::Srgb as u32]);
            server.event(manager, manager::EVT_SUPPORTED_FEATURE_OPCODE, &[manager::Feature::Parametric as u32]);
            feedback::REQ_GET_PREFERRED_PARAMETRIC_OPCODE
        };
        server.event(manager, manager::EVT_DONE_OPCODE, &[]);
        assert_eq!(surfaces.len(), 3);
        let mut watches = Vec::new();
        let mut images = Vec::new();
        for &surface in &surfaces {
            let args = server.wait_request(manager, manager::REQ_GET_SURFACE_FEEDBACK_OPCODE);
            assert_eq!(args[1], surface);
            watches.push(args[0]);
            images.push(server.wait_request(args[0], preferred)[0]);
        }
        let ready = shell.ready_rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let open_info = |server: &mut SeatServer, image, identity| {
            if version == 1 {
                server.event(image, description::EVT_READY_OPCODE, &[identity]);
            } else {
                server.event(image, description::EVT_READY2_OPCODE, &[7, identity]);
            }
            server.wait_request(image, description::REQ_GET_INFORMATION_OPCODE)[0]
        };
        let change = |server: &mut SeatServer, slot: usize, identity| {
            if version == 1 {
                server.event(watches[slot], feedback::EVT_PREFERRED_CHANGED_OPCODE, &[identity]);
            } else {
                server.event(watches[slot], feedback::EVT_PREFERRED_CHANGED2_OPCODE, &[7, identity]);
            }
            server.wait_request(watches[slot], preferred)[0]
        };
        let fields = |server: &mut SeatServer, id, p: P, tf: T| {
            server.event(id, info::EVT_PRIMARIES_NAMED_OPCODE, &[p as u32]);
            server.event(id, info::EVT_TF_NAMED_OPCODE, &[tf as u32]);
        };
        let updates = || shell.comp_rx.try_iter().filter_map(|msg| match msg {
            CompMsg::SurfaceWorkingSpace { surface, space, .. } => Some((surface, space)),
            _ => None,
        }).collect::<Vec<_>>();

        let main = open_info(&mut server, images[0], 10);
        let menu = open_info(&mut server, images[1], 11);
        let tip = open_info(&mut server, images[2], 12);
        fields(&mut server, main, P::Srgb, T::Gamma22);
        fields(&mut server, menu, P::Srgb, T::Srgb);
        fields(&mut server, tip, P::Bt2020, T::St2084Pq);
        server.event(tip, info::EVT_DONE_OPCODE, &[]);
        server.roundtrip(1);
        assert_eq!(updates(), [(Some(PopupSlot::Tooltip), Rec2100Pq)]);

        let next = change(&mut server, 1, 13);
        let next_menu = open_info(&mut server, next, 13);
        fields(&mut server, next_menu, P::DisplayP3, T::Hlg);
        server.event(next_menu, info::EVT_DONE_OPCODE, &[]);
        server.event(menu, info::EVT_DONE_OPCODE, &[]);
        server.event(toplevel, xdg_toplevel::EVT_CONFIGURE_OPCODE, &[700, 500, 0]);
        server.event(xdg, xdg_surface::EVT_CONFIGURE_OPCODE, &[100]);
        server.event(main, info::EVT_DONE_OPCODE, &[]);
        server.roundtrip(2);
        assert_eq!(updates(), [(Some(PopupSlot::Menu), Rec2100Pq)], "an SDR gamma 2.2 main surface keeps the encoded working space");

        let main_again = change(&mut server, 0, 14);
        let main_again = open_info(&mut server, main_again, 14);
        fields(&mut server, main_again, P::Bt2020, T::St2084Pq);
        server.event(main_again, info::EVT_DONE_OPCODE, &[]);
        let unknown = change(&mut server, 1, 15);
        let unknown = open_info(&mut server, unknown, 15);
        server.event(unknown, info::EVT_TF_NAMED_OPCODE, &[99]);
        server.event(unknown, info::EVT_DONE_OPCODE, &[]);
        let failed = change(&mut server, 2, 16);
        server.event(failed, description::EVT_FAILED_OPCODE, &[0, 1, 0]);
        server.roundtrip(3);
        assert_eq!(updates(), [(None, Rec2100Pq), (Some(PopupSlot::Menu), Srgb), (Some(PopupSlot::Tooltip), Srgb)]);

        let srgb = change(&mut server, 0, 17);
        let srgb = open_info(&mut server, srgb, 17);
        fields(&mut server, srgb, P::Srgb, T::Srgb);
        server.event(srgb, info::EVT_DONE_OPCODE, &[]);
        server.roundtrip(4);
        assert_eq!(updates(), [(None, Srgb)]);
        if version == 3 {
            use wayland_protocols::wp::color_management::v1::client::{
                wp_color_management_surface_v1 as surface, wp_image_description_creator_params_v1 as params,
            };
            let compositor = ready.compositor;
            let init = std::thread::spawn(move || {
                let fallback = compositor.srgb_description(None).unwrap();
                compositor.flush();
                (compositor, fallback)
            });
            let creator = server.wait_request(manager, manager::REQ_CREATE_PARAMETRIC_CREATOR_OPCODE)[0];
            assert_eq!(server.wait_request(creator, params::REQ_SET_PRIMARIES_NAMED_OPCODE), [P::Srgb as u32]);
            assert_eq!(server.wait_request(creator, params::REQ_SET_TF_NAMED_OPCODE), [T::Srgb as u32]);
            let fallback_image = server.wait_request(creator, params::REQ_CREATE_OPCODE)[0];
            server.event(fallback_image, description::EVT_READY2_OPCODE, &[8, 21]);
            let (compositor, fallback) = init.join().unwrap();
            let setter = server.wait_request(manager, manager::REQ_GET_SURFACE_OPCODE);
            assert_eq!(setter[1], surfaces[0]);
            let slot = Some(PopupSlot::Menu);
            let popup_fallback = compositor.srgb_description(slot).unwrap();
            compositor.flush();
            let popup_setter = server.wait_request(manager, manager::REQ_GET_SURFACE_OPCODE);
            assert_eq!(popup_setter[1], surfaces[1]);
            let next = change(&mut server, 1, 29);
            let id = open_info(&mut server, next, 29);
            fields(&mut server, id, P::DisplayP3, T::Gamma28);
            server.event(id, info::EVT_LUMINANCES_OPCODE, &[2000, 80, 80]);
            server.event(id, info::EVT_DONE_OPCODE, &[]);
            server.roundtrip(5);
            let preferred = shell.comp_rx.try_iter().find_map(|msg| match msg {
                CompMsg::SurfaceWorkingSpace { surface, output, .. } if surface == slot => output,
                _ => None,
            }).unwrap();
            assert_eq!(preferred.identity, (7u64 << 32) | 29);
            assert_eq!(preferred.encoding.primaries, ctk_runtime::platform::OutputPrimaries::DisplayP3);
            assert_eq!(preferred.encoding.transfer, ctk_runtime::platform::OutputTransfer::Gamma28);
            fallback();
            (preferred.describe)();
            popup_fallback();
            compositor.flush();
            let intent = manager::RenderIntent::Perceptual as u32;
            assert_eq!(server.wait_request(setter[0], surface::REQ_SET_IMAGE_DESCRIPTION_OPCODE), [fallback_image, intent]);
            assert_eq!(server.wait_request(popup_setter[0], surface::REQ_SET_IMAGE_DESCRIPTION_OPCODE), [next, intent]);
            assert_eq!(server.wait_request(popup_setter[0], surface::REQ_SET_IMAGE_DESCRIPTION_OPCODE), [fallback_image, intent]);
        } else {
            assert!(ready.compositor.srgb_description(None).is_none());
        }
        ready.shell.send(ShellCmd::CloseWindow);
        shell.shell.join().unwrap().unwrap();
    }
}
