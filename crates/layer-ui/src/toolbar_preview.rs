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
pub(crate) struct PadGeometry { pub size: [f32; 2], pub scale: f32, pub text: [[f32; 4]; 2] }
impl PadGeometry {
    pub(crate) fn stamp(self, preview: crate::BrushPreview) -> StampGeometry {
        let [width, height] = self.size;
        let density = (height * self.scale).max(SWATCH_FRAME[1] as f32) / height;
        let columns = ((width * density / 4.).round() as u32 * 4).clamp(4, MAX_BRUSH_STAMP_SIDE);
        let rows = ((columns as f32 * height / width).round() as u32).clamp(1, MAX_BRUSH_STAMP_SIDE);
        let canvas_height = crate::PREVIEW_CANVAS[1] as f32;
        let unit = canvas_height / height;
        let text = self.text.map(|[x, y, w, h]| if w > 0. && h > 0. {
            Rect { min: Point { x: x * unit, y: y * unit }, max: Point { x: (x + w) * unit, y: (y + h) * unit } }.outset(PAD_TEXT_GAP * unit)
        } else { Rect::EMPTY });
        StampGeometry { preview, canvas: [canvas_height * width / height, canvas_height], frame: [columns, rows], text }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StampGeometry { pub preview: crate::BrushPreview, pub canvas: [f32; 2], pub frame: [u32; 2], pub text: [Rect; 2] }
impl StampGeometry {
    pub(crate) fn swatch(preview: crate::BrushPreview) -> Self {
        Self { preview, canvas: crate::PREVIEW_CANVAS.map(|side| side as f32), frame: SWATCH_FRAME, text: [Rect::EMPTY; 2] }
    }
    fn bounds(self) -> Rect {
        let [width, height] = self.canvas;
        Rect { min: Point { x: 0., y: 0. }, max: Point { x: width, y: height } }
    }
    fn clear_of_text(self, dabs: &[layer_render::Dab], [scale, lift]: [f32; 2]) -> Option<[f32; 2]> {
        let height = self.canvas[1];
        let text: Vec<Rect> = self.text.into_iter().filter(|rect| !rect.is_empty()).collect();
        let mut blocked: Vec<[f32; 2]> = dabs.iter().map(|dab| dab.bounds()).flat_map(|dab| text.iter()
            .filter(move |rect| dab.min.x < rect.max.x && dab.max.x > rect.min.x)
            .map(move |rect| [rect.min.y - dab.max.y, rect.max.y - dab.min.y])).collect();
        if !blocked.iter().any(|[start, end]| *start < 0. && *end > 0.) {
            return None;
        }
        let swept = dabs.iter().fold(Rect::EMPTY, |swept, dab| swept.union(dab.bounds()));
        if scale == 1. {
            blocked.sort_by(|a, b| a[0].total_cmp(&b[0]));
            let blocked = blocked.into_iter().fold(Vec::<[f32; 2]>::new(), |mut merged, [start, end]| {
                match merged.last_mut() {
                    Some(last) if start < last[1] => last[1] = last[1].max(end),
                    _ => merged.push([start, end]),
                }
                merged
            });
            let free = |shift: &f32| *shift >= -swept.min.y && *shift <= height - swept.max.y && !blocked.iter().any(|[start, end]| shift > start && shift < end);
            if let Some(shift) = blocked.iter().flatten().copied().filter(free).min_by(|a, b| a.abs().total_cmp(&b.abs())) {
                return Some([1., lift + shift]);
            }
        }
        let mut spans: Vec<[f32; 2]> = text.iter().map(|rect| [rect.min.y, rect.max.y]).chain([[height, height]]).collect();
        spans.sort_by(|a, b| a[0].total_cmp(&b[0]));
        let (mut band, mut top) = ([0., 0.], 0f32);
        for [start, end] in spans {
            if start - top > band[1] - band[0] { band = [top, start]; }
            top = top.max(end);
        }
        let [low, high] = [swept.min.y, swept.max.y].map(|y| (y - lift) / scale);
        let fitted = ((band[1] - band[0]) / (high - low)).min(1.);
        (fitted > 0.).then(|| [fitted, (band[0] + band[1] - fitted * (low + high)) * 0.5])
    }
}
pub(crate) type PreviewKey = (StampPurpose, BrushSnapshot, Option<std::sync::Arc<layer_core::paper::PaperSurface>>, Option<StampGeometry>);

pub const SWATCH_FRAME: [u32; 2] = [400, 80];
const PAD_TEXT_GAP: f32 = 2.;
const SWATCH_FIT_ATTEMPTS: u32 = 4;

pub fn swatch_stroke(preview: &crate::BrushPreview, brush: &mut BrushSnapshot, canvas: [f32; 2]) -> Vec<layer_engine::PenEvent> {
    let lean = brush.contact.is_some_and(|c| c.dry.is_some()).then_some(std::f32::consts::FRAC_PI_4);
    brush.diameter = preview.diameter(canvas);
    if !preview.wet_mix {
        brush.wet_mix.dilution = 0.0;
    }
    brush.bounds.minimum_size = brush.bounds.minimum_size.min(brush.diameter).max(0.01);
    brush.bounds.maximum_size = brush.bounds.maximum_size.max(brush.diameter).max(brush.bounds.minimum_size);
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    let samples: Vec<_> = preview.samples(canvas).collect();
    let last = samples.len().saturating_sub(1);
    samples.into_iter().enumerate().map(|(i, sample)| {
        let tilt = lean.map(|lean| [lean, 0.0]).or(sample.tilt);
        let mut flags = layer_engine::SampleFlags::PRIMARY;
        if tilt.is_some() {
            flags.0 |= layer_engine::SampleFlags::MEASURED_TILT.0;
        }
        layer_engine::PenEvent {
            device_id: 1,
            sequence: i as u64,
            timestamp_ns: sample.micros * 1_000,
            view_revision: 0,
            surface_position: Point { x: sample.position[0], y: sample.position[1] },
            pressure: sample.pressure,
            tilt_radians: tilt.unwrap_or_default(),
            twist_radians: 0.0,
            distance: 0.0,
            phase: if i == 0 { layer_engine::PenPhase::Down } else if i == last { layer_engine::PenPhase::Up } else { layer_engine::PenPhase::Move },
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
        self.preview_key_with(purpose, self.shown_brush(), None)
    }
    pub(crate) fn preview_key_with(&self, purpose: StampPurpose, brush: BrushSnapshot, geometry: Option<StampGeometry>) -> PreviewKey {
        let document = self.engine().document();
        let paper = brush.grain.is_some().then(|| std::sync::Arc::new(document.paper(document.working.target)));
        (purpose, brush, paper, geometry)
    }
    #[cfg(test)]
    pub(crate) fn stamp_request(&self) -> Result<(BrushStampRequest, f32), String> {
        self.stamp_request_for(self.preview_key(), self.state().brush.tool)
    }
    fn stamp_request_for(&self, key: PreviewKey, tool: Tool) -> Result<(BrushStampRequest, f32), String> {
        let (purpose, mut brush, paper, geometry) = key;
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
        let mut swatch_frame = (Rect::EMPTY, [0; 2]);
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
            StampPurpose::Swatch(_) | StampPurpose::Pad => {
                let Some(swatch) = geometry else { return Err("The preview has no size".into()) };
                swatch_frame = (swatch.bounds(), swatch.frame);
                let stroke = |mut brush: BrushSnapshot, [scale, lift]: [f32; 2]| {
                    let mut events = swatch_stroke(&swatch.preview, &mut brush, [swatch.canvas[0], swatch.canvas[1] * scale]);
                    events.iter_mut().for_each(|event| event.surface_position.y += lift);
                    let target_dabs = (MAX_BRUSH_PAD_DABS * 7 / 8) as f32;
                    let mut attempts = 1;
                    loop {
                        let (resolved, points, mut dabs) = self
                            .engine()
                            .resolve_preview_stroke(&brush, &events, [1., 0., 0., 1., 0., 0.], 1., false)
                            .map_err(|e| e.to_string())?;
                        if dabs.len() <= MAX_BRUSH_PAD_DABS || attempts == SWATCH_FIT_ATTEMPTS {
                            dabs.truncate(MAX_BRUSH_PAD_DABS);
                            return Ok::<_, String>((resolved, points, dabs));
                        }
                        brush.spacing = (brush.spacing * dabs.len() as f32 / target_dabs).clamp(0.005, 10.0);
                        attempts += 1;
                    }
                };
                let mut placement = [1., 0.];
                let (mut resolved, mut points, mut dabs) = stroke(brush.clone(), placement)?;
                for _ in 0..SWATCH_FIT_ATTEMPTS {
                    let Some(clear) = swatch.clear_of_text(&dabs, placement) else { break };
                    placement = clear;
                    (resolved, points, dabs) = stroke(brush.clone(), placement)?;
                }
                brush = resolved;
                (points, dabs)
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
            StampPurpose::Swatch(_) | StampPurpose::Pad => swatch_frame.0,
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
            StampPurpose::Swatch(_) | StampPurpose::Pad => (1., swatch_frame.1),
        };
        let colored_ground = matches!(purpose, StampPurpose::Pad)
            && shape_strength.is_none()
            && brush.previews_in_color();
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
        let preview = self.tools.preview_of(self.state().brush.preset)?;
        let key = self.preview_key_with(StampPurpose::Pad, self.shown_brush(), Some(pad.stamp(preview)));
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
