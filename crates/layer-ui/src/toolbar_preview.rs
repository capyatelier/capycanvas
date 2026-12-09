//! Brush-slider bookmarks and asynchronous contact previews.
use crate::*;
use layer_core::{BrushSnapshot, BrushTaper, Rect, Stroke, StrokeId, StrokePoint, StrokeTool, TaperMode, Point};
use layer_render::{CanvasRenderer, BrushStampRequest, DabStyle, MAX_BRUSH_PAD_DABS, MAX_BRUSH_STAMP_CONTACTS, MAX_BRUSH_STAMP_SIDE};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SliderBookmarks {
    size: Vec<f32>,
    strength: Vec<f32>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SliderBookmark {
    pub value: f32,
    pub fill: f64,
    pub selected: bool,
}
impl SliderBookmarks {
    pub fn values(&self, binding: &ToolbarNumericBinding) -> &[f32] {
        match binding {
            ToolbarNumericBinding::BrushSize => &self.size,
            ToolbarNumericBinding::BrushStrength => &self.strength,
        }
    }
    pub(crate) fn validate(&self) -> Result<(), WorkspaceValidationError> {
        for binding in [
            ToolbarNumericBinding::BrushSize,
            ToolbarNumericBinding::BrushStrength,
        ] {
            let values = self.values(&binding);
            if values.len() > 32 {
                return Err("Too many slider bookmarks".into());
            }
            for &value in values {
                binding.numeric().validate(value, binding.label())?;
            }
            if values.windows(2).any(|v| v[0] >= v[1]) {
                return Err("Slider bookmarks must be sorted and unique".into());
            }
        }
        Ok(())
    }
    pub(crate) fn toggle(
        &mut self,
        binding: &ToolbarNumericBinding,
        value: f32,
        localizer: &Localizer,
    ) -> Result<(), String> {
        let value = binding
            .numeric()
            .resolve(
                value as f64,
                NumericOperation::Value {
                    value: value as f64,
                },
            ).map_err(|reason| reason.message(localizer))?
            .value as f32;
        let values = match binding {
            ToolbarNumericBinding::BrushSize => &mut self.size,
            ToolbarNumericBinding::BrushStrength => &mut self.strength,
        };
        if let Some(i) = values.iter().position(|&v| v == value) {
            values.remove(i);
        } else {
            if values.len() >= 32 {
                return Err("Remove a slider bookmark before adding another".into());
            }
            values.push(value);
            values.sort_by(f32::total_cmp);
        }
        Ok(())
    }
    pub fn view(
        &self,
        binding: &ToolbarNumericBinding,
        current: Option<f32>,
    ) -> Vec<SliderBookmark> {
        self.values(binding)
            .iter()
            .map(|&value| SliderBookmark {
                value,
                fill: binding
                    .numeric()
                    .resolve(value as f64, NumericOperation::Format)
                    .unwrap()
                    .fill,
                selected: current.is_some_and(|v| (v - value).abs() < 0.00001),
            })
            .collect()
    }
}

/// Only taps snap to nearby marks, within 18 logical pixels (at most 15% of
/// travel). Hosts supply measured thumb travel; drags pass no bookmarks.
pub fn slider_bookmark_value(
    control: ToolbarControl,
    values: &[f32],
    position: f64,
    travel: f64,
    localizer: &Localizer,
) -> Result<f64, String> {
    let numeric = control.slider().ok_or("Not a slider")?.numeric();
    if !position.is_finite() || !travel.is_finite() || travel <= 0. {
        return Err(NumericError::InvalidPosition.message(localizer));
    }
    let tolerance = (18. / travel).min(0.15);
    let nearest = values
        .iter()
        .filter_map(|&value| {
            numeric.validate(value, "Bookmark").ok()?;
            let fill = numeric
                .resolve(value as f64, NumericOperation::Format)
                .ok()?
                .fill;
            Some(((fill - position).abs(), value))
        })
        .filter(|(distance, _)| *distance <= tolerance)
        .min_by(|a, b| a.0.total_cmp(&b.0));
    Ok(if let Some((_, value)) = nearest {
        value as f64
    } else {
        numeric
            .resolve(0., NumericOperation::Position { position }).map_err(|reason| reason.message(localizer))?
            .value
    })
}

#[derive(Serialize)]
pub struct SliderPreviewLayout {
    pub side: f32,
    pub radius: f32,
    pub bookmark: Bounds,
    pub icon: f32,
    pub caption: Bounds,
    pub stamp: Bounds,
    pub viewport: Bounds,
    pub header_fade: f32,
    pub header_fade_opacity: f32,
    pub opacity: f32,
    pub text: String,
}
pub fn slider_preview_layout(
    control: ToolbarControl,
    style: TileStyle,
    value: f32,
    length: f32,
    extent: f32,
    view_scale: f32,
    localizer: &Localizer,
) -> Result<SliderPreviewLayout, String> {
    let binding = control.slider().ok_or("Not a slider")?;
    if !extent.is_finite() || extent <= 0. || !view_scale.is_finite() || view_scale <= 0. {
        return Err("Invalid stamp extent".into());
    }
    binding.numeric().validate(value, binding.label()).map_err(|reason| reason.message(localizer))?;
    let tile = style.size()[1];
    let icon = tile * 4. / 9.;
    let inset = (tile - icon) / 2.;
    let grown = tile - TILE_SIZE;
    let side = if length.is_finite() {
        length.clamp(160. + grown, 240. + grown)
    } else {
        180. + grown
    };
    let available = side - tile - 16.;
    let fitted = binding != ToolbarNumericBinding::BrushSize;
    let diameter = if fitted {
        available * 0.8
    } else {
        value * extent.clamp(0.02, 50.) * view_scale
    };
    Ok(SliderPreviewLayout {
        side,
        radius: style.corner_radius(),
        bookmark: Bounds {
            x: side - tile,
            y: 0.,
            width: tile,
            height: tile,
        },
        icon,
        caption: Bounds {
            x: inset,
            y: 0.,
            width: side - tile - inset,
            height: tile,
        },
        stamp: Bounds {
            x: (side - diameter) / 2.,
            y: if fitted {
                tile + (available - diameter) / 2.
            } else {
                (side - diameter) / 2.
            },
            width: diameter,
            height: diameter,
        },
        viewport: if fitted {
            Bounds {
                x: 8.,
                y: tile,
                width: side - 16.,
                height: side - tile - 8.,
            }
        } else {
            Bounds {
                x: 0.,
                y: 0.,
                width: side,
                height: side,
            }
        },
        header_fade: if fitted { 0. } else { 65. * tile / TileStyle::Medium.size()[1] },
        header_fade_opacity: 0.5,
        opacity: 1.,
        text: format!(
            "{}: {}",
            localizer.text(if binding == ToolbarNumericBinding::BrushSize { MessageId::TOOL_CONTROL_GROUP_SIZE } else { binding.label() }),
            binding.numeric().compact_text(value as f64)
        ),
    })
}

#[derive(Clone, Serialize)]
pub struct BrushStamp {
    pub request_id: u64,
    pub pending: bool,
    pub width: u32,
    pub height: u32,
    pub extent: f32,
    pub view_scale: f32,
    pub rgba: bool,
    #[serde(serialize_with = "stamp_alpha")]
    pub alpha: Vec<u8>,
}
fn stamp_alpha<S:serde::Serializer>(alpha:&[u8],serializer:S)->Result<S::Ok,S::Error> {
    serializer.serialize_bytes(alpha)
}
#[derive(Default)]
pub(crate) struct StampRequests {
    next: u64,
    flight: Option<(u64, ToolbarContext, PreviewKey, f32)>,
    ready: Vec<(ToolbarContext, PreviewKey, BrushStamp)>,
    failure: Option<String>,
}
impl StampRequests {
    pub(crate) fn invalidate(&mut self) { self.flight=None; self.ready.clear(); self.failure=None; }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StampPurpose { Dab, Taper, Pad, Swatch(u32) }
impl StampPurpose {
    fn kept(self, owner: ToolbarContext, context: ToolbarContext) -> bool { owner == context || matches!(self, Self::Swatch(_)) }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PadGeometry { pub size: [f32; 2], pub scale: f32 }
impl PadGeometry {
    fn tip_scale(self, tip: f32) -> f32 { PAD_TIP_HEIGHT * self.size[1] / tip.max(0.01) }
    fn frame(self, scale: f32) -> (Rect, [u32; 2]) {
        let [width, height] = self.size;
        let columns = ((width * self.scale / 4.).round() as u32 * 4).clamp(4, MAX_BRUSH_STAMP_SIDE);
        let rows = ((columns as f32 * height / width).round() as u32).clamp(1, MAX_BRUSH_STAMP_SIDE);
        (Rect { min: Point { x: 0., y: 0. }, max: Point { x: width / scale, y: height / scale } }, [columns, rows])
    }
}
pub(crate) type PreviewKey = (StampPurpose, BrushSnapshot, Option<std::sync::Arc<layer_core::paper::PaperSurface>>, Option<PadGeometry>);

const PAD_TIP_HEIGHT: f32 = 0.55;
const PAD_FIT_ATTEMPTS: u32 = 4;
const PAD_SYNTHETIC_STEP_MICROS: u32 = 5_000;
pub const SWATCH_FRAME: [u32; 2] = [400, 80];
pub const SWATCH_DIAMETER: f32 = 42.;
const SWATCH_STROKE_X: [f32; 2] = [26., 374.];
const SWATCH_STROKE_Y: [f32; 2] = [24., 50.];
const SWATCH_STROKE_LENGTH: f32 = 360.;
const SWATCH_MARGIN_X: f32 = 2.;
const SWATCH_MARGIN_TOP: f32 = 2.;
const SWATCH_MARGIN_BOTTOM: f32 = 6.;
const SWATCH_FIT_ATTEMPTS: u32 = 4;

pub fn swatch_stroke() -> impl Iterator<Item = [f32; 3]> {
    (0..=120).map(|i| {
        let t = i as f32 / 120.;
        [26. + 348. * t, 37. + 13. * (t * std::f32::consts::TAU).sin(), 0.16 + 0.84 * (t * std::f32::consts::PI).sin().max(0.).powf(0.65)]
    })
}

pub(crate) fn sample_pad_events([width, height]: [f32; 2], surface_scale: f32) -> Vec<layer_engine::PenEvent> {
    let samples = 120u32;
    let flags = layer_engine::SampleFlags(
        layer_engine::SampleFlags::PRIMARY.0
            | layer_engine::SampleFlags::MEASURED_TILT.0
            | layer_engine::SampleFlags::BARREL_TWIST.0,
    );
    (0..=samples).map(|i| {
        let t = i as f32 / samples as f32;
        let x = width * (0.08 + 0.84 * t);
        let y = height * (0.5 + 0.16 * (std::f32::consts::TAU * t).sin());
        let pressure = 0.35 + 0.65 * (std::f32::consts::PI * t).sin().max(0.).powf(0.7);
        let twist = 0.35 * (std::f32::consts::PI * t).sin().max(0.);
        let phase = if i == 0 {
            layer_engine::PenPhase::Down
        } else if i == samples {
            layer_engine::PenPhase::Up
        } else {
            layer_engine::PenPhase::Move
        };
        layer_engine::PenEvent {
            device_id: 1,
            sequence: u64::from(i),
            timestamp_ns: u64::from(i * PAD_SYNTHETIC_STEP_MICROS) * 1_000,
            view_revision: 0,
            surface_position: Point { x: x * surface_scale, y: y * surface_scale },
            pressure,
            tilt_radians: [layer_core::BrushDryMedia::WRITING_TILT_RADIANS, 0.0],
            twist_radians: twist,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Mouse,
            flags,
        }
    }).collect()
}

fn swatch_events(tilt: f32) -> Vec<layer_engine::PenEvent> {
    let mut flags = layer_engine::SampleFlags::PRIMARY;
    if tilt != 0. {
        flags.0 |= layer_engine::SampleFlags::MEASURED_TILT.0;
    }
    let points: Vec<[f32; 3]> = swatch_stroke().collect();
    let last = points.len().saturating_sub(1);
    points.into_iter().enumerate().map(|(i, [x, y, pressure])| {
        let phase = if i == 0 {
            layer_engine::PenPhase::Down
        } else if i == last {
            layer_engine::PenPhase::Up
        } else {
            layer_engine::PenPhase::Move
        };
        layer_engine::PenEvent {
            device_id: 1,
            sequence: i as u64,
            timestamp_ns: (i as u64) * u64::from(PAD_SYNTHETIC_STEP_MICROS) * 1_000,
            view_revision: 0,
            surface_position: Point { x, y },
            pressure,
            tilt_radians: [tilt, 0.0],
            twist_radians: 0.0,
            distance: 0.0,
            phase,
            tool: layer_engine::ToolKind::Mouse,
            flags,
        }
    }).collect()
}

pub(crate) fn shape_only(tool: Tool, brush: &BrushSnapshot) -> bool {
    tool == Tool::Eraser || brush.moves_paint_only() || crate::tools::is_retouching(tool)
}

const TAPER_PREVIEW_DIAMETER: f32 = 16.;
const STAMP_ROWS: u32 = 192;

fn taper_preview_widths(taper: &BrushTaper) -> f32 {
    match taper.mode {
        TaperMode::Fixed => {
            let [start, end] = taper.fixed_widths;
            (start + end + 2.).max(3. * start.max(end)).min(28.)
        }
        TaperMode::Off | TaperMode::Auto | TaperMode::Proportional => 12.,
    }
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(crate) fn preview_key(&self) -> PreviewKey {
        let purpose = if self.ring_previews_taper() { StampPurpose::Taper } else { StampPurpose::Dab };
        self.preview_key_with(purpose, self.engine().configured_brush().clone(), None)
    }
    pub(crate) fn preview_key_with(&self, purpose: StampPurpose, brush: BrushSnapshot, pad: Option<PadGeometry>) -> PreviewKey {
        let document = self.engine().document();
        let paper = brush.grain.is_some().then(|| std::sync::Arc::new(document.paper(document.working.target)));
        (purpose, brush, paper, pad)
    }
    #[cfg(test)]
    pub(crate) fn stamp_request(&self) -> Result<(BrushStampRequest, f32), String> {
        self.stamp_request_for(self.preview_key(), self.state().brush.tool)
    }
    fn stamp_request_for(&self, key: PreviewKey, tool: Tool) -> Result<(BrushStampRequest, f32), String> {
        let (purpose, mut brush, paper, pad) = key;
        let tilt = if brush.contact.is_some_and(|c| c.dry.is_some()) {
            layer_core::BrushDryMedia::WRITING_TILT_RADIANS
        } else { std::f32::consts::FRAC_PI_4 };
        let point = |x: f32, elapsed_micros: u32| StrokePoint { position: Point {x,y:0.}, pressure: 1.,
            tilt: [tilt, 0.], twist: 0., elapsed_micros };
        let target = self.engine().document().working.target.unwrap_or(layer_core::SourceTarget::Paint(layer_core::authored::PaintHandle::INVALID));
        let resolve_single = |brush: &BrushSnapshot, points: &[StrokePoint]| -> Result<Vec<layer_render::Dab>, String> {
            if brush.execution == layer_core::BrushExecution::Liquify {
                return Ok(layer_engine::DabGenerator::new(self.engine().document().composition().color.space)
                    .cursor_contacts(points[0], brush));
            }
            let stroke = Stroke::new(StrokeId(1), target, StrokeTool::Brush, brush.clone(),
                std::sync::Arc::<[StrokePoint]>::from(points)).map_err(|e| e.to_string())?;
            let mut dabs = Vec::new();
            layer_engine::DabGenerator::generate(&stroke,
                self.engine().document().composition().color.space, &mut dabs);
            Ok(dabs)
        };
        let mut pad_frame = (Rect::EMPTY, [0; 2]);
        let (points, dabs) = match purpose {
            StampPurpose::Dab => {
                let mut dab_brush = brush.clone();
                dab_brush.taper.mode = TaperMode::Off;
                let points = vec![point(0., 0)];
                let dabs = resolve_single(&dab_brush, &points)?;
                (points, dabs)
            }
            StampPurpose::Taper => {
                brush.diameter = TAPER_PREVIEW_DIAMETER;
                brush.stabilization.strength = 0.;
                brush.taper = brush.taper.for_input(false);
                let length = taper_preview_widths(&brush.taper) * TAPER_PREVIEW_DIAMETER;
                let mut step = 1f32;
                loop {
                    let count = (length / step).ceil() as u32;
                    let points: Vec<_> = (0..=count).map(|i| point((i as f32 * step).min(length) - length * 0.5, i * 1000)).collect();
                    let dabs = resolve_single(&brush, &points)?;
                    if dabs.len() <= MAX_BRUSH_STAMP_CONTACTS || points.len() <= 2 { break (points, dabs); }
                    step = (step * dabs.len() as f32 / (MAX_BRUSH_STAMP_CONTACTS - 4) as f32).max(length / (MAX_BRUSH_STAMP_CONTACTS - 4) as f32);
                }
            }
            StampPurpose::Swatch(_) => {
                let swatch_tilt = if brush.contact.is_some_and(|c| c.dry.is_some()) { std::f32::consts::FRAC_PI_4 } else { 0. };
                let events = swatch_events(swatch_tilt);
                let initial_scatter = brush.path.jitter_across.max(brush.path.jitter_along).max(0.);
                brush.diameter = (SWATCH_DIAMETER / (1. + 2. * initial_scatter)).clamp(0.05, SWATCH_DIAMETER);
                brush.bounds.minimum_size = brush.bounds.minimum_size.min(brush.diameter).max(0.01);
                brush.bounds.maximum_size = brush.bounds.maximum_size.max(brush.bounds.minimum_size);
                let target_dabs = (MAX_BRUSH_PAD_DABS * 7 / 8) as f32;
                let min_spacing = SWATCH_STROKE_LENGTH * f32::from(brush.shape.count.max(1))
                    / (target_dabs * brush.diameter.max(0.05));
                if brush.spacing < min_spacing {
                    brush.spacing = min_spacing.clamp(0.005, 10.0);
                }
                let allow_left = SWATCH_STROKE_X[0] - SWATCH_MARGIN_X;
                let allow_right = SWATCH_FRAME[0] as f32 - SWATCH_MARGIN_X - SWATCH_STROKE_X[1];
                let allow_top = SWATCH_STROKE_Y[0] - SWATCH_MARGIN_TOP;
                let allow_bottom = SWATCH_FRAME[1] as f32 - SWATCH_MARGIN_BOTTOM - SWATCH_STROKE_Y[1];
                let mut attempts = 1;
                loop {
                    let (resolved, points, mut dabs) = self
                        .engine()
                        .resolve_preview_stroke(&brush, &events, [1., 0., 0., 1., 0., 0.], 1., false)
                        .map_err(|e| e.to_string())?;
                    let swept = dabs.iter().fold(Rect::EMPTY, |bounds, dab| bounds.union(dab.bounds()));
                    let over = if swept.is_empty() {
                        1.0
                    } else {
                        ((SWATCH_STROKE_X[0] - swept.min.x) / allow_left)
                            .max((swept.max.x - SWATCH_STROKE_X[1]) / allow_right)
                            .max((SWATCH_STROKE_Y[0] - swept.min.y) / allow_top)
                            .max((swept.max.y - SWATCH_STROKE_Y[1]) / allow_bottom)
                            .max(1.0)
                    };
                    let shrink = if over > 1.01 { over * 1.02 } else { 1.0 };
                    let projected = dabs.len() as f32 * shrink;
                    if (shrink <= 1.0 && dabs.len() <= MAX_BRUSH_PAD_DABS) || attempts == SWATCH_FIT_ATTEMPTS {
                        brush = resolved;
                        dabs.truncate(MAX_BRUSH_PAD_DABS);
                        break (points, dabs);
                    }
                    if shrink > 1.0 {
                        brush.diameter = (brush.diameter / shrink).clamp(0.05, SWATCH_DIAMETER);
                        brush.bounds.minimum_size = brush.bounds.minimum_size.min(brush.diameter).max(0.01);
                        brush.bounds.maximum_size = brush.bounds.maximum_size.max(brush.bounds.minimum_size);
                    }
                    if projected > MAX_BRUSH_PAD_DABS as f32 {
                        brush.spacing = (brush.spacing * (projected / target_dabs)).clamp(0.005, 10.0);
                    }
                    attempts += 1;
                }
            }
            StampPurpose::Pad => {
                let pad = pad.ok_or("The pad has no size")?;
                let events = sample_pad_events(pad.size, pad.scale);
                let mut tip_brush = brush.clone();
                tip_brush.taper.mode = TaperMode::Off;
                let tip = resolve_single(&tip_brush, &[point(0., 0)])?
                    .iter()
                    .fold(brush.diameter, |tip, dab| tip.max(2. * dab.radii[0].max(dab.radii[1])));
                let (mut scale, mut attempts) = (pad.tip_scale(tip), 1);
                loop {
                    let doc_per_surface = 1. / (scale * pad.scale);
                    let surface_to_document = [doc_per_surface, 0., 0., doc_per_surface, 0., 0.];
                    let (resolved, points, mut dabs) = self
                        .engine()
                        .resolve_preview_stroke(
                            &brush,
                            &events,
                            surface_to_document,
                            scale * pad.scale,
                            false,
                        )
                        .map_err(|e| e.to_string())?;
                    if dabs.len() <= MAX_BRUSH_PAD_DABS || attempts == PAD_FIT_ATTEMPTS {
                        brush = resolved;
                        pad_frame = pad.frame(scale);
                        dabs.truncate(MAX_BRUSH_PAD_DABS);
                        break (points, dabs);
                    }
                    scale *= dabs.len() as f32 / (MAX_BRUSH_PAD_DABS * 7 / 8) as f32;
                    attempts += 1;
                }
            }
        };
        let geometry = || {
            let mut geometry = brush.clone(); geometry.flow = 1.; geometry.opacity = 1.;
            geometry.color_rgba_linear[3] = 1.;
            resolve_single(&geometry, &points)
        };
        let bounds = match purpose {
            StampPurpose::Dab => {
                let radius = geometry()?.iter().fold((brush.diameter*0.5).max(0.005), |radius, dab| {
                    let bounds = dab.bounds();
                    radius.max(bounds.min.x.abs()).max(bounds.min.y.abs())
                        .max(bounds.max.x.abs()).max(bounds.max.y.abs())
                });
                Rect { min: Point {x:-radius,y:-radius}, max: Point {x:radius,y:radius} }
            }
            StampPurpose::Swatch(_) => Rect { min: Point { x: 0., y: 0. }, max: Point { x: SWATCH_FRAME[0] as f32, y: SWATCH_FRAME[1] as f32 } },
            StampPurpose::Pad => pad_frame.0,
            StampPurpose::Taper => {
                let swept = geometry()?.iter().fold(Rect::EMPTY, |bounds, dab| bounds.union(dab.bounds()));
                let aspect = TAPER_STAMP[0] / TAPER_STAMP[1];
                let half_width = swept.min.x.abs().max(swept.max.x.abs()).max(swept.min.y.abs().max(swept.max.y.abs()) * aspect).max(0.005);
                Rect { min: Point {x:-half_width,y:-half_width/aspect}, max: Point {x:half_width,y:half_width/aspect} }
            }
        };
        let shape_strength = shape_only(tool, &brush).then(|| if matches!(purpose, StampPurpose::Swatch(_)) { 1. }
            else { ToolbarNumericBinding::BrushStrength.field(self.state()).map_or(1., |f| f.value) });
        let mut style = DabStyle::for_brush(&brush, StrokeTool::Brush);
        style.paper = paper.map(|surface| layer_core::paper::PaperBinding { surface, target_offset: [0; 2] });
        let (extent, size) = match purpose {
            StampPurpose::Dab => ((bounds.max.x - bounds.min.x)/brush.diameter.max(0.01), [STAMP_ROWS; 2]),
            StampPurpose::Taper => (1., [(STAMP_ROWS as f32 * TAPER_STAMP[0] / TAPER_STAMP[1] / 4.).round() as u32 * 4, STAMP_ROWS]),
            StampPurpose::Pad => (1., pad_frame.1),
            StampPurpose::Swatch(_) => (1., SWATCH_FRAME),
        };
        let colored_ground = matches!(purpose, StampPurpose::Pad)
            && brush.mixes_stamp_paint()
            && shape_strength.is_none();
        Ok((BrushStampRequest { style, dabs, bounds, shape_strength, size, colored_ground }, extent))
    }

    pub(crate) fn receive_brush_stamps(&mut self) {
        let context = self.state().toolbar_context();
        self.brush_stamps.ready.retain(|(owner, key, _)| key.0.kept(*owner, context));
        while let Some(result) = self.renderer_mut().take_brush_stamp() {
            let image = match result {
                Ok(image) => image,
                Err(error) => { self.brush_stamps.flight = None; self.brush_stamps.failure = Some(error.to_string()); return; }
            };
            if let Some((id, owner, key, extent)) = self.brush_stamps.flight.take_if(|(id, ..)| *id == image.request_id)
                && key.0.kept(owner, context) {
                self.brush_stamps.ready.retain(|(_, ready, _)| ready.0 != key.0);
                self.brush_stamps.ready.push((owner, key, BrushStamp {
                    request_id: id,
                    pending: false,
                    width: image.width,
                    height: image.height,
                    extent,
                    view_scale: 1.,
                    rgba: image.stride == image.width.saturating_mul(4),
                    alpha: image.bytes,
                }));
            }
        }
    }

    pub fn toolbar_stamp(&mut self, context: ToolbarContext, known_request: Option<u64>) -> Result<Option<BrushStamp>, String> {
        if context != self.state().toolbar_context() { return Err("Obsolete brush preview".into()); }
        let key = self.preview_key();
        self.stamp_for(context, key, known_request, self.state().brush.tool)
    }

    pub fn brush_pad_stamp(&mut self, known_request: Option<u64>) -> Result<Option<BrushStamp>, String> {
        if self.state().brush_settings.is_none() { return Err("Brush Settings is closed".into()); }
        if !self.brush_editable() { return Ok(None); }
        let Some(pad) = self.brush_pad() else { return Ok(None) };
        let context = self.state().toolbar_context();
        let key = self.preview_key_with(StampPurpose::Pad, self.engine().configured_brush().clone(), Some(pad));
        self.stamp_for(context, key, known_request, self.state().brush.tool)
    }

    pub(crate) fn stamp_for(&mut self, context: ToolbarContext, key: PreviewKey, known_request: Option<u64>, tool: Tool) -> Result<Option<BrushStamp>, String> {
        self.receive_brush_stamps();
        if let Some(failure) = self.brush_stamps.failure.take() { return Err(failure); }
        let strict_key = matches!(key.0, StampPurpose::Pad | StampPurpose::Swatch(_));
        let slot = self.brush_stamps.ready.iter().position(|(_, ready, _)| ready.0 == key.0);
        let delivered = slot
            .and_then(|slot| self.brush_stamps.ready.get_mut(slot))
            .filter(|(_, ready_key, stamp)| !stamp.alpha.is_empty() && (!strict_key || *ready_key == key))
            .map(|(_, _, stamp)| { let alpha = std::mem::take(&mut stamp.alpha); BrushStamp { alpha, ..stamp.clone() } });
        let ready = slot.and_then(|slot| self.brush_stamps.ready.get(slot));
        let matches_key = ready.is_some_and(|(_, k, _)| *k == key);
        let current = ready.is_some_and(|(_, _, stamp)|
            matches_key &&
            (known_request == Some(stamp.request_id) || delivered.as_ref().is_some_and(|d| d.request_id == stamp.request_id)));
        if self.brush_stamps.flight.is_none() && !current {
            let (request, extent) = self.stamp_request_for(key.clone(), tool)?;
            let id = self.brush_stamps.next.wrapping_add(1);
            if self.renderer_mut().request_brush_stamp(id, &request).map_err(|e|e.to_string())? {
                self.brush_stamps.next = id;
                self.brush_stamps.flight = Some((id, context, key, extent));
            }
        }
        let fallback = slot
            .and_then(|slot| self.brush_stamps.ready.get(slot))
            .filter(|(_, _, stamp)| !strict_key || matches_key || known_request == Some(stamp.request_id))
            .map(|(_, _, stamp)| stamp.clone());
        Ok(delivered.or(fallback)
            .map(|mut stamp| { stamp.pending = !current; stamp.view_scale = self.document_scale(); stamp }))
    }
}
