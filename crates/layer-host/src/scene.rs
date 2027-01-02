//! Per-frame scene inputs shared by the native presenters. Hosts own surface
//! acquisition, pacing, presenter construction and presentation.
use crate::NativeHost;
use layer_render_wgpu::{
    BackdropBlurStyle, BackdropRegion, OverviewPlacement, ViewportPresenter,
    local_tone::GpuToneGuide,
};
use layer_ui::CanvasCursor;
use serde::Deserialize;
use std::sync::Arc;

const MAX_SLOTS: usize = 32;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavigatorSlot {
    pub bounds: [f32; 4],
    pub clip: [f32; 4],
    pub order: i32,
    #[serde(default = "opaque")]
    pub opacity: f32,
}

fn opaque() -> f32 { 1. }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SlotUnits {
    #[default]
    Logical,
    Physical,
}

/// Navigator image slots in native layout coordinates. Empty slots are dropped.
#[derive(Default)]
pub struct Navigators {
    slots: Vec<NavigatorSlot>,
    units: SlotUnits,
}
impl Navigators {
    pub fn new(units: SlotUnits) -> Self {
        Self {
            slots: Vec::new(),
            units,
        }
    }

    pub fn set(&mut self, mut slots: Vec<NavigatorSlot>) -> Result<bool, String> {
        if slots.len() > MAX_SLOTS
            || slots
                .iter()
                .any(|s| !s.bounds.iter().chain(&s.clip).all(|v| v.is_finite())
                    || !s.opacity.is_finite() || !(0. ..=1.).contains(&s.opacity))
        {
            return Err("Invalid Navigator geometry".into());
        }
        slots.retain(|s| s.bounds[2] > 0. && s.bounds[3] > 0. && s.clip[2] > 0. && s.clip[3] > 0.);
        slots.sort_by_key(|s| s.order);
        let changed = self.slots != slots;
        self.slots = slots;
        Ok(changed)
    }

    pub fn count(&self) -> usize {
        self.slots.len()
    }

    /// Surface-pixel placements that sample the live composition and camera.
    pub fn placements(&self, host: &NativeHost, scale: f32) -> Vec<OverviewPlacement> {
        let state = host.session.state();
        let document = host.session.engine().document();
        let fg = state.palette.text.linear();
        let units = match self.units {
            SlotUnits::Logical => 1.,
            SlotUnits::Physical => scale,
        };
        self.slots
            .iter()
            .filter_map(|slot| {
                let [x, y, w, h] = slot.bounds.map(|v| v / units);
                let g = layer_ui::NavigatorGeometry::new(
                    &state.camera,
                    [document.composition().size[0], document.composition().size[1]],
                    [w, h],
                )?;
                Some(OverviewPlacement {
                    bounds: [
                        (x + g.image.x) * scale,
                        (y + g.image.y) * scale,
                        g.image.width * scale,
                        g.image.height * scale,
                    ],
                    clip: Some(slot.clip.map(|v| v / units * scale)),
                    work_area: g.work_area.map(|[a, b]| [(x + a) * scale, (y + b) * scale]),
                    outline_linear: [fg[0], fg[1], fg[2]],
                    scale,
                    opacity: slot.opacity,
                })
            })
            .collect()
    }
}

pub struct SceneDisplay {
    /// Surface pixels per logical point.
    pub scale: f32,
    /// Display headroom for the SDR-relative HDR view.
    pub headroom: f32,
    pub blank_presented: bool,
    /// The platform compositor tone maps the HDR surface itself.
    pub compositor_hdr: bool,
}
pub struct SceneComposition {
    pub staged: bool,
    pub ready: bool,
}

impl NativeHost {
    pub fn prepare_canvas_presentation(&mut self, presenter: &ViewportPresenter) -> bool {
        let ready = self.session.engine().backend().0.as_ref().is_some_and(|gpu| presenter.pipelines_ready(gpu));
        if self.chrome_ready != ready {
            self.chrome_ready = ready;
            self.invalidate_snapshot();
        }
        self.dirty |= !ready || self.session.engine().backend().0.as_ref()
            .is_some_and(|gpu| !presenter.prepare_color_picker(gpu));
        ready
    }
    pub fn poll_canvas_presentation(&mut self, presenter: &mut ViewportPresenter) -> Result<(), String> {
        if self.session.rendering_suspended() { return Ok(()); }
        let uses_glass = self.session.uses_glass();
        let Some(renderer)=self.session.renderer_mut().0.as_mut() else { return Ok(()); };
        presenter.set_uses_glass(renderer, uses_glass);
        renderer.poll_startup().map_err(|e|e.to_string())?;
        presenter.prepare_paper_lighting(renderer);
        let progress=renderer.poll_startup().map_err(|e|e.to_string())?;
        if let Some(error) = presenter.required_error(renderer) {
            return Err(error);
        }
        self.dirty|=presenter.prepare_paper_lighting(renderer)!=presenter.paper_lighting_drawn();
        if self.startup!=progress {
            self.startup=progress;
            self.invalidate_snapshot();
        }
        Ok(())
    }

    /// Applies this frame's cursor, color picker, proof, HDR view, tone guide,
    /// navigators and glass.
    pub fn compose_scene(
        &mut self,
        presenter: &mut ViewportPresenter,
        cursor: &mut CanvasCursor,
        navigators: &Navigators,
        glass: &[BackdropRegion],
        tone: Option<Arc<GpuToneGuide>>,
        display: SceneDisplay,
    ) -> Result<SceneComposition, String> {
        let error = |e: layer_render_wgpu::GpuRasterError| e.to_string();
        self.session.update_canvas_cursor(cursor);
        self.session.append_layer_overlay(&mut cursor.segments);
        let proof = self.proof.lut(&self.session);
        let staged = display.blank_presented && self.startup.canvas_ready;
        let overviews = navigators.placements(self, display.scale);
        self.navigator_shown = !overviews.is_empty();
        let session = &self.session;
        let state = session.state();
        let style = state.palette.glass;
        let backdrop = if style.transparency.enabled() {
            glass
        } else {
            &[]
        };
        let gpu = session
            .engine()
            .backend()
            .0
            .as_deref()
            .ok_or("Missing native renderer")?;
        let rendition = session
            .engine()
            .document()
            .composition().color
            .depth
            .is_float()
            .then(|| session.effective_sdr_rendition());
        let (mode, headroom) = if !session.hdr_presentation_allowed() {
            (layer_render_wgpu::HdrViewMode::SdrRendition, 1.)
        } else if display.compositor_hdr {
            if rendition.is_none() { return Err("HDR output requires HDR artwork".into()); }
            (layer_render_wgpu::HdrViewMode::Compositor, 1.)
        } else {
            (layer_render_wgpu::HdrViewMode::Shoulder, display.headroom.max(1.))
        };
        presenter
            .set_hdr_view(gpu, rendition, headroom, mode)
            .map_err(error)?;
        presenter
            .set_gpu_local_tone_guide(gpu, tone)
            .map_err(error)?;
        presenter
            .set_proof(gpu, proof, state.soft_proof, state.gamut_warning)
            .map_err(error)?;
        presenter.set_cursor(gpu.device(), &cursor.segments, layer_render_wgpu::OutputScale::new(display.scale));
        presenter.set_color_picker(session.color_picker_overlay());
        presenter.set_overviews(gpu, &overviews);
        presenter.set_backdrop(
            gpu,
            backdrop,
            BackdropBlurStyle {
                levels: style.blur.levels,
                offset: style.blur.offset,
            },
            session.hold_canvas_backdrop(),
        );
        let ready = self.prepare_canvas_presentation(presenter);
        Ok(SceneComposition {staged, ready})
    }
    /// `None` when the composed frame presents. A frame with no picture keeps
    /// only the host's own demand, so a renderer waiting on an input sleeps
    /// until that input's wake.
    pub fn withheld_frame(&self, composition: &SceneComposition) -> Option<layer_render::FrameDemand> {
        let presentable = self.session.engine().backend().0.as_ref()
            .is_some_and(|gpu| gpu.has_presentable_frame());
        (!composition.ready || !presentable).then(|| self.frame_demand())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigator_opacity_survives_layout_and_rejects_invalid_values() {
        let host = NativeHost::new(layer_ui::Platform::Android).unwrap();
        let mut slot: NavigatorSlot = serde_json::from_value(serde_json::json!({
            "bounds":[0.,0.,200.,100.],"clip":[0.,0.,200.,100.],"order":0,
        })).unwrap();
        assert_eq!(slot.opacity, 1.);
        let mut navigators = Navigators::default();
        for opacity in [0., 0.25, 1.] {
            slot.opacity = opacity;
            navigators.set(vec![slot.clone()]).unwrap();
            assert_eq!(navigators.placements(&host, 2.)[0].opacity, opacity);
        }
        for opacity in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            slot.opacity = opacity;
            assert!(navigators.set(vec![slot.clone()]).is_err());
            assert_eq!(navigators.placements(&host, 2.)[0].opacity, 1.);
        }
    }

    #[test]
    fn navigator_slots_are_bounded_ordered_and_scaled() {
        let host = NativeHost::new(layer_ui::Platform::Mac).unwrap();
        let slot = |x: f32, order: i32| NavigatorSlot {
            bounds: [x, 20., 264., 200.],
            clip: [x, 30., 200., 170.],
            order,
            opacity: 1.,
        };
        let mut navigators = Navigators::default();
        assert!(navigators.set(vec![slot(30., 9), slot(10., 3)]).unwrap());
        assert!(!navigators.set(vec![slot(10., 3), slot(30., 9)]).unwrap());
        let logical = navigators.placements(&host, 2.);
        assert_eq!(logical.len(), 2);
        assert!(logical[0].bounds[0] < logical[1].bounds[0]);
        assert_eq!(logical[0].clip, Some([20., 60., 400., 340.]));
        assert_eq!(logical[0].scale, 2.);
        let mut empty = slot(0., 0);
        empty.bounds[2] = 0.;
        assert!(navigators.set(vec![empty]).unwrap());
        assert_eq!(navigators.count(), 0);
        let mut invalid = slot(0., 0);
        invalid.clip[0] = f32::NAN;
        assert!(navigators.set(vec![invalid]).is_err());
        assert!(navigators.set(vec![slot(0., 0); 33]).is_err());
        navigators.set(vec![slot(10., 3)]).unwrap();
        let mut physical = Navigators::new(SlotUnits::Physical);
        physical
            .set(vec![NavigatorSlot {
                bounds: [20., 40., 528., 400.],
                clip: [20., 60., 400., 340.],
                order: 3,
                opacity: 1.,
            }])
            .unwrap();
        let from_physical = physical.placements(&host, 2.);
        let from_logical = navigators.placements(&host, 2.);
        assert_eq!(from_physical[0].bounds, from_logical[0].bounds);
        assert_eq!(from_physical[0].clip, from_logical[0].clip);
        let mut host = host;
        host.dispatch(layer_ui::UiAction::Invoke {
            command: layer_ui::CommandId::RotateRight,
        })
        .unwrap();
        let rotated = navigators.placements(&host, 2.)[0];
        assert_eq!(rotated.bounds, from_logical[0].bounds);
        assert_ne!(rotated.work_area, from_logical[0].work_area);
        let scaled = navigators.placements(&host, 1.)[0];
        assert_eq!(scaled.bounds, rotated.bounds.map(|v| v / 2.));
    }
}
