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
    srgb: OnceLock<(manager::WpColorManagerV1, Arc<ReadyImage>)>,
    tooltip: OnceLock<Surface>,
}

impl ColorOutputs {
    fn surface(&self, slot: PopupSlot) -> &OnceLock<Surface> {
        let PopupSlot::Tooltip = slot;
        &self.tooltip
    }

    pub(super) fn prepare(self: &Arc<Self>, slot: PopupSlot, wl_surface: &WlSurface, qh: &QueueHandle<ShellState>) -> Option<DescribeSurface> {
        let (manager, image) = self.srgb.get()?;
        self.surface(slot).get_or_init(|| manager.get_surface(wl_surface, qh, ()));
        Some(self.publisher(slot, image.clone()))
    }

    pub(super) fn publisher(self: &Arc<Self>, slot: PopupSlot, image: Arc<ReadyImage>) -> DescribeSurface {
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
        if let Some(surface) = self.tooltip.take() { surface.destroy(); }
        if let Some((manager, _)) = self.srgb.take() { manager.destroy(); }
    }
}

pub(super) struct SrgbRequest {
    manager: manager::WpColorManagerV1,
    image: ReadyImage,
}

impl SrgbRequest {
    pub(super) fn new(manager: &manager::WpColorManagerV1, tf: manager::TransferFunction, qh: &QueueHandle<ShellState>) -> Self {
        let params = manager.create_parametric_creator(qh, ());
        params.set_primaries_named(manager::Primaries::Srgb);
        params.set_tf_named(tf);
        Self { manager: manager.clone(), image: ReadyImage(params.create(qh, SrgbImage)) }
    }
}

pub(super) struct SrgbImage;

wayland_client::delegate_noop!(ShellState: ignore Parameters);
wayland_client::delegate_noop!(ShellState: ignore Surface);

impl Dispatch<description::WpImageDescriptionV1, SrgbImage> for ShellState {
    fn event(state: &mut Self, _: &description::WpImageDescriptionV1, event: description::Event, _: &SrgbImage, _: &Connection, _: &QueueHandle<Self>) {
        let ready = match event {
            description::Event::Ready { .. } | description::Event::Ready2 { .. } => true,
            description::Event::Failed { .. } => false,
            _ => return,
        };
        let Some(SrgbRequest { manager, image }) = state.color_feedback.srgb_request.take() else { return };
        if ready {
            let _ = state.color_feedback.outputs.srgb.set((manager, Arc::new(image)));
        } else {
            manager.destroy();
        }
    }
}
