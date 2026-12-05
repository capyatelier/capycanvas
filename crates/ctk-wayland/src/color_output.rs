use super::{Connection, Dispatch, PopupSlot, QueueHandle, ShellState, WlSurface};
use ctk_runtime::platform::DescribeSurface;
use std::sync::{Arc, OnceLock};
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_v1::WpColorManagementSurfaceV1 as Surface,
    wp_color_manager_v1 as manager,
    wp_image_description_creator_params_v1::WpImageDescriptionCreatorParamsV1 as Parameters,
    wp_image_description_v1 as description,
};

pub(super) struct ReadyImage(pub description::WpImageDescriptionV1);
impl Drop for ReadyImage {
    fn drop(&mut self) { self.0.destroy(); }
}

#[derive(Default)]
pub(super) struct ColorOutputs {
    pub support: OnceLock<(manager::WpColorManagerV1, manager::TransferFunction)>,
    fallback: OnceLock<Option<Arc<ReadyImage>>>,
    surfaces: [OnceLock<Surface>; 3],
}

impl ColorOutputs {
    fn surface(&self, slot: Option<PopupSlot>) -> &OnceLock<Surface> {
        &self.surfaces[match slot { None => 0, Some(PopupSlot::Menu) => 1, Some(PopupSlot::Tooltip) => 2 }]
    }

    pub(super) fn prepare(self: &Arc<Self>, slot: Option<PopupSlot>, wl_surface: &WlSurface,
        conn: &Connection, qh: &QueueHandle<ShellState>,
    ) -> Option<DescribeSurface> {
        let (manager, tf) = self.support.get()?;
        let fallback = self.fallback.get_or_init(|| default_image(conn, manager, *tf)).clone()?;
        self.surface(slot).get_or_init(|| manager.get_surface(wl_surface, qh, ()));
        Some(self.publisher(slot, fallback))
    }

    pub(super) fn publisher(self: &Arc<Self>, slot: Option<PopupSlot>, image: Arc<ReadyImage>) -> DescribeSurface {
        let outputs = self.clone();
        Arc::new(move || {
            if let Some(surface) = outputs.surface(slot).get() {
                surface.set_image_description(&image.0, manager::RenderIntent::Perceptual);
            }
        })
    }
}

impl Drop for ColorOutputs {
    fn drop(&mut self) {
        for surface in &mut self.surfaces {
            if let Some(surface) = surface.take() { surface.destroy(); }
        }
        if let Some((manager, _)) = self.support.take() { manager.destroy(); }
    }
}

#[derive(Default)]
struct InitialDescription { ready: Option<bool> }

fn default_image(conn: &Connection, manager: &manager::WpColorManagerV1, tf: manager::TransferFunction) -> Option<Arc<ReadyImage>> {
    let mut queue = conn.new_event_queue();
    let qh = queue.handle();
    let params = manager.create_parametric_creator(&qh, ());
    params.set_primaries_named(manager::Primaries::Srgb);
    params.set_tf_named(tf);
    let image = Arc::new(ReadyImage(params.create(&qh, ())));
    let mut state = InitialDescription::default();
    while state.ready.is_none() { queue.blocking_dispatch(&mut state).ok()?; }
    state.ready.unwrap_or(false).then_some(image)
}

wayland_client::delegate_noop!(InitialDescription: ignore Parameters);
wayland_client::delegate_noop!(ShellState: ignore Surface);

impl Dispatch<description::WpImageDescriptionV1, ()> for InitialDescription {
    fn event(state: &mut Self, _: &description::WpImageDescriptionV1, event: description::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            description::Event::Ready { .. } | description::Event::Ready2 { .. } => state.ready = Some(true),
            description::Event::Failed { .. } => state.ready = Some(false),
            _ => {}
        }
    }
}
