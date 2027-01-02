//! Latest-point coalescing and color policy, shared by every host. One GPU
//! sample can be in flight; neither pointer events nor frames wait for it.
use crate::{ColorState, LayerCanvasTool};
use layer_core::color::{RgbColor, RgbSpace};
use layer_render::{CanvasRenderer, ColorPickerOverlay, ColorSampleArea, ColorSampleRequest, ColorSampleSource};
use serde::{Deserialize, Serialize};

pub const COLOR_SAMPLE_WIDTHS: [u32; 5] = layer_core::ARTWORK_SAMPLE_WIDTHS;

pub const LOUPE_RADIUS: f32 = 69.;

pub fn finger_loupe_offset(logical_height_and_mm: Option<[f32; 2]>, scale: f32) -> f32 {
    logical_height_and_mm.filter(|[_, mm]| *mm > 0.).map_or(67., |[height, mm]| {
        (height * 10. / mm + 23.).clamp(59., 87.)
    }) * scale
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColorLoupe {
    pub full: ColorPickerOverlay,
    pub finger: bool,
}
impl ColorLoupe {
    pub fn at(self, share: f32) -> ColorPickerOverlay {
        let Self { full, finger } = self;
        let drop = if finger { full.radius * full.scale * (1. - share) } else { 0. };
        ColorPickerOverlay { center: [full.center[0], full.center[1] + drop], radius: full.radius * share, ..full }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorPickerStyle {
    #[default]
    Glass,
    Eyedropper,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ColorPickerAction {
    Toggle,
    Settings { anchor: crate::DrawerAnchor },
    Style { style: ColorPickerStyle },
    Source { layer: bool },
    Editor { original: RgbColor },
}
#[derive(Clone, Debug, Serialize)]
pub struct ColorPickerState {
    pub calibrating: bool,
    pub style: ColorPickerStyle,
    pub layer: bool,
    pub sample_width: u32,
    pub can_sample_layer: bool,
    pub preview: Option<RgbColor>,
    pub sample_sizes: &'static [u32],
    pub editor: bool,
    pub picked: Option<RgbColor>,
    pub sample_point: Option<[f32; 2]>,
    pub loupe_point: Option<[f32; 2]>,
}
impl crate::UiState {
    pub fn preview_colors(&self) -> std::borrow::Cow<'_, ColorState> {
        if !self.color_picker.calibrating && !self.color_picker.editor && let Some(sample) = self.color_picker.preview {
            let mut colors = self.display_colors().clone();
            if colors.set_color(sample).is_ok() {
                return std::borrow::Cow::Owned(colors);
            }
        }
        std::borrow::Cow::Borrowed(self.display_colors())
    }
}

#[derive(Default)]
pub(crate) struct Picking {
    pub previous: Option<LayerCanvasTool>,
    pub original: Option<RgbColor>,
    pub position: Option<[f32; 2]>,
    pub published_point: [Option<[f32; 2]>; 2],
    pub touch: Option<u64>,
    pub held_at: Option<[f32; 2]>,
    pub finishing: bool,
    pub consumed: Vec<(crate::PointerKind, u64)>,
}

#[derive(Default)]
pub(crate) struct Eyedropper {
    pub finger_offset: Option<f32>,
    pub calibration: Option<crate::session::calibration::Calibration>,
    pub editor: bool,
    pub layer: bool,
    pub area: ColorSampleArea,
    pub picking: Picking,
    pub preview_only: bool,
    pub sample: Option<RgbColor>,
    generation: u64,
    layer_pick_id: Option<u64>,
    last: Option<(ColorSampleSource, [u32; 2])>,
    queued: Option<ColorSampleRequest>,
    pending: bool,
}
pub(crate) enum SampleOutcome {
    Color(RgbColor),
    Layer(Option<layer_core::OccurrenceHandle>),
}
impl Eyedropper {
    pub fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.layer_pick_id = None;
        self.last = None;
        self.sample = None;
        self.queued = None;
    }
    pub fn queue(&mut self, source: ColorSampleSource, position: [u32; 2]) {
        if self.last == Some((source, position)) {
            return;
        }
        self.layer_pick_id = None;
        self.sample = None;
        self.last = Some((source, position));
        self.queued = Some(ColorSampleRequest {
            request_id: self.generation,
            source,
            position,
            area: self.area,
        });
    }
    pub fn queue_layer_pick(&mut self, position: [u32; 2]) {
        self.generation = self.generation.wrapping_add(1);
        self.last = None;
        self.sample = None;
        self.layer_pick_id = Some(self.generation);
        self.queued = Some(ColorSampleRequest {
            request_id: self.generation,
            source: ColorSampleSource::TopLayer,
            position,
            area: ColorSampleArea::Point,
        });
    }
    pub fn renderer_replaced(&mut self) {
        self.cancel();
        self.pending = false;
    }
    pub(crate) fn owes_color(&self) -> bool { self.picking.finishing || self.busy() && !self.preview_only }
    pub fn busy(&self) -> bool {
        self.pending || self.queued.is_some() || self.calibration.as_ref().is_some_and(|calibration| calibration.request.is_some())
    }
    pub fn poll<R: CanvasRenderer>(
        &mut self,
        renderer: &mut R,
        space: RgbSpace,
    ) -> Result<Option<SampleOutcome>, String> {
        if !self.busy() {
            return Ok(None);
        }
        let mut outcome = None;
        if let Some(result) = renderer.take_color_sample() {
            self.pending = false;
            let sample = result.map_err(|e| e.to_string())?;
            if sample.request_id == self.generation {
                if self.layer_pick_id == Some(sample.request_id) {
                    self.layer_pick_id = None;
                    outcome = Some(SampleOutcome::Layer(sample.layer));
                } else {
                    self.sample = None;
                    if sample.rgba[3] > 0.0 {
                        let [r, g, b, _] = sample.rgba;
                        let color = RgbColor::from_linear(space, [r, g, b, 1.])?;
                        self.sample = Some(color);
                        outcome = Some(SampleOutcome::Color(color));
                    }
                }
            }
        }
        if !self.pending
            && let Some(request) = self.queued
            && renderer
                .request_color_sample(request)
                .map_err(|e| e.to_string())?
        {
            self.queued = None;
            self.pending = true;
        }
        Ok(outcome)
    }
}

impl Default for ColorPickerState {
    fn default() -> Self {
        Self { calibrating: false, style: ColorPickerStyle::Glass, layer: false, sample_width: 1,
            can_sample_layer: false, preview: None, sample_sizes: &COLOR_SAMPLE_WIDTHS, editor: false, picked: None, sample_point: None, loupe_point: None }
    }
}

/// Small, reversible color-panel publication; never a workspace or paint edit.
#[derive(Serialize)]
pub struct PickerPreview<'a> {
    pub fill_gesture: &'a Option<crate::FillGestureView>,
    pub picker: &'a ColorPickerState,
    pub colors: std::borrow::Cow<'a, ColorState>,
    pub view: crate::ColorPanelView,
    pub bubble_colors: Vec<(u32, crate::BubbleColorPresentation)>,
}
impl<R: CanvasRenderer> crate::UiSession<R> {
    pub fn color_preview(&self) -> PickerPreview<'_> {
        let colors = self.state().preview_colors();
        let view = colors.view_mapped(self.effective_sdr_rendition(), self.localization());
        let bubble_colors = self.bubble_color_previews(&colors);
        PickerPreview { fill_gesture:&self.state().fill_gesture, picker: &self.state().color_picker, colors, view, bubble_colors }
    }
}
