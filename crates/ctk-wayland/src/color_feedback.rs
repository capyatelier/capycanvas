use super::{CompMsg, CompSender, Connection, Dispatch, ObjectId, PopupSlot, Proxy, QueueHandle, ShellState, WEnum};
use ctk_runtime::platform::{ChromeWorkingSpace, ChromeOutput, OutputPrimaries, OutputTransfer, PreferredOutput};
use std::sync::Arc;
use super::color_output::{ColorOutputs, ReadyImage};
use std::collections::HashMap;
use wayland_protocols::wp::color_management::v1::client::{
    wp_color_management_surface_feedback_v1 as feedback, wp_color_manager_v1 as manager,
    wp_image_description_info_v1 as info, wp_image_description_v1 as description,
};

type Slot = Option<PopupSlot>;
type Image = description::WpImageDescriptionV1;
type Feedback = feedback::WpColorManagementSurfaceFeedbackV1;
pub(super) use manager::WpColorManagerV1 as ColorManager;

#[derive(Default)]
pub(super) struct ColorFeedback {
    pub outputs: Arc<ColorOutputs>,
    srgb: Option<manager::TransferFunction>,
    srgb_primaries: bool,
    perceptual: bool,
    parametric: bool,
    surfaces: HashMap<Slot, SurfaceFeedback>,
}

impl ColorFeedback {
    pub(super) fn new(outputs: Arc<ColorOutputs>) -> Self { Self { outputs, ..Default::default() } }
}

#[derive(Default)]
struct PreferredColor {
    primaries: Option<manager::Primaries>,
    transfer: Option<manager::TransferFunction>,
    identity: u64,
    luminance: Option<(u32, u32, u32)>,
    target_luminance: Option<(u32, u32)>,
    primaries_xy: Option<[i32; 8]>,
    target_xy: Option<[i32; 8]>,
}

impl PreferredColor {
    fn encoding(&self) -> Option<ChromeOutput> {
        use manager::{Primaries as P, TransferFunction as T};
        let (min, max, reference) = self.luminance?;
        if reference == 0 || reference != max || self.target_luminance.is_some_and(|v| v != (min, max)) ||
            self.target_xy.is_some() && self.target_xy != self.primaries_xy { return None; }
        let primaries = match self.primaries? {
            P::Srgb => OutputPrimaries::Srgb,
            P::DisplayP3 => OutputPrimaries::DisplayP3,
            P::Bt2020 => OutputPrimaries::Bt2020,
            _ => return None,
        };
        let transfer = match self.transfer? {
            T::Srgb | T::CompoundPower24 => OutputTransfer::Srgb,
            T::Gamma22 => OutputTransfer::Gamma22,
            T::Gamma28 => OutputTransfer::Gamma28,
            _ => return None,
        };
        Some(ChromeOutput { primaries, transfer })
    }

    fn working_space(&self) -> ChromeWorkingSpace {
        use manager::{Primaries as P, TransferFunction as T};
        match (self.primaries, self.transfer) {
            (Some(P::Srgb), Some(T::Srgb | T::ExtSrgb | T::CompoundPower24 | T::ExtLinear))
            | (Some(P::Bt2020), Some(T::ExtLinear)) => ChromeWorkingSpace::Srgb,
            (Some(P::Srgb | P::Pal | P::Ntsc | P::Bt2020 | P::DisplayP3),
             Some(T::Gamma22 | T::Gamma28 | T::Bt1886 | T::ExtLinear | T::Srgb | T::ExtSrgb |
                  T::CompoundPower24 | T::St2084Pq | T::Hlg)) => ChromeWorkingSpace::Rec2100Pq,
            _ => ChromeWorkingSpace::Srgb,
        }
    }
}

struct SurfaceFeedback {
    feedback: Feedback,
    image: Option<Image>,
    color: PreferredColor,
    applied: (ChromeWorkingSpace, Option<u64>),
}

impl SurfaceFeedback {
    fn request(&mut self, slot: Slot, parametric: bool, qh: &QueueHandle<ShellState>) {
        if let Some(old) = self.image.take() { old.destroy(); }
        self.color = PreferredColor::default();
        self.image = Some(if parametric {
            self.feedback.get_preferred_parametric(qh, slot)
        } else {
            self.feedback.get_preferred(qh, slot)
        });
    }

    fn finish(&mut self, slot: Slot, valid: bool, tx: &CompSender, outputs: &Arc<ColorOutputs>) {
        let Some(image) = self.image.take() else { return };
        let image = Arc::new(ReadyImage(image));
        let space = if valid { self.color.working_space() } else { ChromeWorkingSpace::Srgb };
        let output = valid.then(|| self.color.encoding()).flatten().map(|encoding| PreferredOutput {
            encoding, identity: self.color.identity, describe: outputs.publisher(slot, image),
        });
        let key = (space, output.as_ref().map(|o| o.identity));
        if self.applied != key {
            self.applied = key;
            let _ = tx.send(CompMsg::SurfaceWorkingSpace { surface: slot, space, output });
        }
    }
}

impl Drop for SurfaceFeedback {
    fn drop(&mut self) {
        if let Some(image) = self.image.take() { image.destroy(); }
        self.feedback.destroy();
    }
}

impl Dispatch<ColorManager, ()> for ShellState {
    fn event(state: &mut Self, manager: &ColorManager, event: manager::Event,
        _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        match event {
            manager::Event::SupportedFeature { feature: WEnum::Value(manager::Feature::Parametric) } => {
                state.color_feedback.parametric = true;
            }
            manager::Event::SupportedIntent { render_intent: WEnum::Value(manager::RenderIntent::Perceptual) } => state.color_feedback.perceptual = true,
            manager::Event::SupportedPrimariesNamed { primaries: WEnum::Value(manager::Primaries::Srgb) } => state.color_feedback.srgb_primaries = true,
            manager::Event::SupportedTfNamed { tf: WEnum::Value(tf @ (manager::TransferFunction::Srgb | manager::TransferFunction::CompoundPower24)) } => {
                if state.color_feedback.srgb.is_none() || tf == manager::TransferFunction::CompoundPower24 { state.color_feedback.srgb = Some(tf); }
            }
            manager::Event::Done => {
                let color = &mut state.color_feedback;
                for (slot, surface) in [(None, &state.surface), (Some(PopupSlot::Menu), &state.menu_surface),
                                        (Some(PopupSlot::Tooltip), &state.tooltip_surface)] {
                    let mut watch = SurfaceFeedback {
                        feedback: manager.get_surface_feedback(surface, qh, slot),
                        image: None, color: PreferredColor::default(), applied: (ChromeWorkingSpace::Srgb, None),
                    };
                    watch.request(slot, color.parametric, qh);
                    color.surfaces.insert(slot, watch);
                }
                if color.parametric && color.perceptual && color.srgb_primaries && let Some(tf) = color.srgb {
                    let _ = color.outputs.support.set((manager.clone(), tf));
                } else { manager.destroy(); }
            }
            _ => {}
        }
    }
}

impl Dispatch<Feedback, Slot> for ShellState {
    fn event(state: &mut Self, _: &Feedback, event: feedback::Event, &slot: &Slot,
        _: &Connection, qh: &QueueHandle<Self>) {
        if matches!(event, feedback::Event::PreferredChanged { .. } | feedback::Event::PreferredChanged2 { .. }) {
            let color = &mut state.color_feedback;
            if let Some(watch) = color.surfaces.get_mut(&slot) {
                watch.request(slot, color.parametric, qh);
            }
        }
    }
}

impl Dispatch<Image, Slot> for ShellState {
    fn event(state: &mut Self, image: &Image, event: description::Event, &slot: &Slot,
        _: &Connection, qh: &QueueHandle<Self>) {
        let Some(watch) = state.color_feedback.surfaces.get_mut(&slot) else { return };
        if watch.image.as_ref() != Some(image) { return; }
        match event {
            description::Event::Ready { identity } => {
                watch.color.identity = identity.into();
                image.get_information(qh, (slot, image.id()));
            }
            description::Event::Ready2 { identity_hi, identity_lo } => {
                watch.color.identity = (u64::from(identity_hi) << 32) | u64::from(identity_lo);
                image.get_information(qh, (slot, image.id()));
            }
            description::Event::Failed { .. } => watch.finish(slot, false, &state.comp_tx, &state.color_feedback.outputs),
            _ => {}
        }
    }
}

impl Dispatch<info::WpImageDescriptionInfoV1, (Slot, ObjectId)> for ShellState {
    fn event(state: &mut Self, _: &info::WpImageDescriptionInfoV1, event: info::Event,
        (slot, image): &(Slot, ObjectId), _: &Connection, _: &QueueHandle<Self>) {
        let Some(watch) = state.color_feedback.surfaces.get_mut(slot) else { return };
        if watch.image.as_ref().is_none_or(|current| current.id() != *image) { return; }
        match event {
            info::Event::PrimariesNamed { primaries } => watch.color.primaries = primaries.into_result().ok(),
            info::Event::TfNamed { tf } => watch.color.transfer = tf.into_result().ok(),
            info::Event::Luminances { min_lum, max_lum, reference_lum } => watch.color.luminance = Some((min_lum, max_lum, reference_lum)),
            info::Event::TargetLuminance { min_lum, max_lum } => watch.color.target_luminance = Some((min_lum, max_lum)),
            info::Event::Primaries { r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y } => watch.color.primaries_xy = Some([r_x,r_y,g_x,g_y,b_x,b_y,w_x,w_y]),
            info::Event::TargetPrimaries { r_x, r_y, g_x, g_y, b_x, b_y, w_x, w_y } => watch.color.target_xy = Some([r_x,r_y,g_x,g_y,b_x,b_y,w_x,w_y]),
            info::Event::Done => watch.finish(*slot, true, &state.comp_tx, &state.color_feedback.outputs),
            _ => {}
        }
    }
}
