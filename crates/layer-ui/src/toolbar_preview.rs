//! Brush-slider bookmarks and asynchronous contact previews.
use crate::*;
use layer_core::{BrushSnapshot, BrushTaper, Rect, Stroke, StrokeId, StrokePoint, StrokeTool, TaperMode, Point};
use layer_render::{CanvasRenderer, BrushStampRequest, DabStyle, MAX_BRUSH_STAMP_CONTACTS, MAX_BRUSH_STAMP_SIDE};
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
    Ok(match slider_bookmark_at(control, values, position, travel) {
        Some(value) => value as f64,
        None => numeric
            .resolve(0., NumericOperation::Position { position }).map_err(|reason| reason.message(localizer))?
            .value,
    })
}

pub fn slider_bookmark_at(control: ToolbarControl, values: &[f32], position: f64, travel: f64) -> Option<f32> {
    let numeric = control.slider()?.numeric();
    if !position.is_finite() || !travel.is_finite() || travel <= 0. {
        return None;
    }
    let tolerance = (18. / travel).min(0.15);
    values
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
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, value)| value)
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
    title: &str,
) -> Result<SliderPreviewLayout, String> {
    let binding = control.slider().ok_or("Not a slider")?;
    if !extent.is_finite() || extent <= 0. || !view_scale.is_finite() || view_scale <= 0. {
        return Err("Invalid stamp extent".into());
    }
    binding.numeric().validate(value, binding.label()).map_err(|_| "Invalid slider value")?;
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
        text: format!("{title}: {}", binding.numeric().compact_text(value as f64)),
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
    flight: Option<(u64, ToolbarContext, PreviewKey, f32, Option<ContactId>)>,
    ready: Vec<(ToolbarContext, PreviewKey, Option<ContactId>, BrushStamp)>,
    failure: Option<String>,
    pad_motion: Option<(ContactId, PreviewKey, u64, u8)>,
    pad_dropped: bool,
    moving: bool,
}
impl StampRequests {
    pub(crate) fn invalidate(&mut self) { self.flight=None; self.ready.clear(); self.failure=None; self.pad_motion=None; self.pad_dropped=false; }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StampPurpose { Dab, Taper, Pad, Swatch(u32) }
impl StampPurpose {
    fn kept(self, owner: ToolbarContext, context: ToolbarContext) -> bool { owner == context || matches!(self, Self::Swatch(_)) }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PadGeometry { pub size: [f32; 2], pub scale: f32, pub text: [[f32; 4]; 2] }
impl PadGeometry {
    pub(crate) fn stamp(self, preview: crate::BrushPreview, ground: [f32; 4]) -> StampGeometry {
        let [width, height] = self.size;
        let density = (height * self.scale).max(SWATCH_FRAME[1] as f32) / height;
        let columns = ((width * density / 4.).round() as u32 * 4).clamp(4, MAX_BRUSH_STAMP_SIDE);
        let rows = ((columns as f32 * height / width).round() as u32).clamp(1, MAX_BRUSH_STAMP_SIDE);
        let canvas_height = crate::PREVIEW_CANVAS[1] as f32;
        let unit = canvas_height / height;
        let text = self.text.map(|[x, y, w, h]| if w > 0. && h > 0. {
            Rect { min: Point { x: x * unit, y: y * unit }, max: Point { x: (x + w) * unit, y: (y + h) * unit } }.outset(PAD_TEXT_GAP * unit)
        } else { Rect::EMPTY });
        StampGeometry { preview, canvas: [canvas_height * width / height, canvas_height], frame: [columns, rows], text, ground: Some(ground) }
    }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct StampGeometry { pub preview: crate::BrushPreview, pub canvas: [f32; 2], pub frame: [u32; 2], pub text: [Rect; 2], pub ground: Option<[f32; 4]> }
impl StampGeometry {
    pub(crate) fn swatch(preview: crate::BrushPreview) -> Self {
        Self { preview, canvas: crate::PREVIEW_CANVAS.map(|side| side as f32), frame: SWATCH_FRAME, text: [Rect::EMPTY; 2], ground: None }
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
pub(crate) type PreviewKey = (
    StampPurpose,
    BrushSnapshot,
    Option<std::sync::Arc<layer_core::paper::PaperSurface>>,
    Option<StampGeometry>,
    layer_core::color::RgbSpace,
    layer_core::BlendSpace,
);

pub const SWATCH_FRAME: [u32; 2] = [400, 80];
const PAD_TEXT_GAP: f32 = 2.;
const SWATCH_FIT_ATTEMPTS: u32 = 4;

fn swatch_pen_event(
    [i, last]: [u32; 2], micros: u64, [x, y]: [f32; 2], pressure: f32,
    tilt_radians: [f32; 2], tool: layer_engine::ToolKind, flags: layer_engine::SampleFlags,
) -> layer_engine::PenEvent {
    let phase = if i == 0 {
        layer_engine::PenPhase::Down
    } else if i == last {
        layer_engine::PenPhase::Up
    } else {
        layer_engine::PenPhase::Move
    };
    layer_engine::PenEvent {
        device_id: 1, sequence: u64::from(i), timestamp_ns: micros * 1_000, view_revision: 0,
        surface_position: Point { x, y }, pressure, tilt_radians, twist_radians: 0.0, distance: 0.0,
        phase, tool, flags,
    }
}

fn clear_dormant_picture_colors(brush: &mut BrushSnapshot) {
    if brush.active_picture_colors() {
        return;
    }
    brush.tip_colors = std::sync::Arc::default();
    if let Some(grain) = brush.grain.as_mut() {
        grain.color = None;
    }
}

pub fn swatch_stroke(preview: &crate::BrushPreview, brush: &mut BrushSnapshot, canvas: [f32; 2]) -> Vec<layer_engine::PenEvent> {
    let lean = brush.contact.is_some_and(|c| c.dry.is_some()).then_some(std::f32::consts::FRAC_PI_4);
    brush.diameter = preview.diameter(canvas);
    if !preview.wet_mix {
        clear_dormant_picture_colors(brush);
        brush.wet_mix = Default::default();
        brush.transport = None;
    }
    brush.bounds.minimum_size = brush.bounds.minimum_size.min(brush.diameter).max(0.01);
    brush.bounds.maximum_size = brush.bounds.maximum_size.max(brush.diameter).max(brush.bounds.minimum_size);
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    let samples: Vec<_> = preview.samples(canvas).collect();
    let last = samples.len().saturating_sub(1) as u32;
    samples.into_iter().enumerate().map(|(i, s)| {
        let tilt = lean.map(|lean| [lean, 0.0]).or(s.tilt);
        let mut flags = layer_engine::SampleFlags::PRIMARY;
        if tilt.is_some() { flags.0 |= layer_engine::SampleFlags::MEASURED_TILT.0; }
        swatch_pen_event(
            [i as u32, last], s.micros, s.position, s.pressure, tilt.unwrap_or_default(),
            layer_engine::ToolKind::Mouse, flags,
        )
    }).collect()
}

fn authored_swatch_events(params: layer_core::StrokePreviewParams) -> Vec<layer_engine::PenEvent> {
    let scale = params.pressure_scale.clamp(-1.0, 1.0);
    let base_az = params.tilt_offset.clamp(-1.0, 1.0) * std::f32::consts::FRAC_PI_2;
    (0..=35u32).map(|i| {
        let t = i as f32 / 35.0;
        let pressure = (params.pressure_min + 2.04 * scale * crate::brush_previews::preview_pressure_response(t))
            .clamp(0.0, 1.0);
        let az = base_az + if i == 0 { 0.0 } else { 0.053_382 };
        let tilt = if az != 0.0 { [1e-3 * az.cos(), 1e-3 * az.sin()] } else { [0.0; 2] };
        swatch_pen_event(
            [i, 35], (u64::from(i) * 1_000_000 + 120) / 240,
            crate::brush_previews::path(t, crate::PROCREATE_PREVIEW_CANVAS),
            pressure, tilt, layer_engine::ToolKind::Pen, layer_engine::SampleFlags::PRIMARY,
        )
    }).collect()
}

fn prepare_authored_preview(
    brush: &mut BrushSnapshot, p: layer_core::StrokePreviewParams, canvas: [f32; 2],
) -> Option<layer_render::Dab> {
    brush.stabilization.strength = 0.;
    brush.stabilization.pressure_smoothing = 0.;
    if !p.wet_mix {
        clear_dormant_picture_colors(brush);
        brush.wet_mix = Default::default();
        brush.transport = None;
    }
    if !brush.active_picture_colors() {
        brush.color_rgba_linear = [1.0; 4];
    }
    brush.opacity = 1.0;
    brush.rendering.burnt_edge = 0.0;
    let (lower, upper) = brush.authored_size_range();
    let scale = canvas[1] / crate::PROCREATE_PREVIEW_CANVAS[1];
    if p.stamp {
        let lo = lower.clamp(0.0, upper);
        let d = ((lo + (upper - lo) * p.size.clamp(0.0, 1.0)) * scale).max(1.0);
        brush.diameter = d;
        let gd = brush.grain.as_ref().map_or(0.0, |g| g.depth);
        return Some(layer_render::Dab {
            center: Point { x: 0.5 * canvas[0], y: 0.5 * canvas[1] }, radii: [0.5 * d; 2], rotation: [1.0, 0.0],
            dilution: 0.0, motion: [0.0; 2], color_rgba_linear: brush.color_rgba_linear, flow: 1.0, hardness: brush.hardness,
            texture_sign: [1.0; 2], material: [gd, 0.0, 0.0, 0.0], previous: [0.0; 4],
            contact: [1.0, 0.0, 0.0, 0.0], previous_contact: [0.0, 0.0, 0.0, 1.0],
        });
    }
    let u = upper / layer_core::tip_unit_px(matches!(brush.tip, layer_core::BrushTip::AnalyticEllipse));
    let h = if u < 4.0 { 9.5 * (0.1 - u.min(0.08)) } else { 0.0 };
    let speed = brush.mappings.iter().find(|m| {
        m.sensor == layer_core::BrushSensor::Speed && m.target == layer_core::BrushTarget::Diameter
    }).map_or(0.0, |m| m.output_scale.abs());
    let raw_s = 0.3 * speed + h + p.size / (u * 0.5).max(1.0);
    let s = if raw_s.is_finite() { raw_s.clamp(0.0, 1.0) } else { 0.0 };
    let lo = lower.min(upper);
    brush.diameter = ((lo + (upper - lo) * s) * scale).max(0.5);
    None
}
pub(crate) fn shape_only(tool: Tool, brush: &BrushSnapshot) -> bool {
    tool == Tool::Eraser || brush.moves_paint_only() || crate::tools::is_retouching(tool)
}

pub(crate) fn pad_mixes_paint(tool: Tool, brush: &BrushSnapshot, preview: &crate::BrushPreview) -> bool {
    let wet_preview = brush.options.as_deref().and_then(|o| o.preview).map_or(preview.wet_mix, |p| p.wet_mix);
    wet_preview && brush.mixes_stamp_paint() && !brush.blends_wet_at_stroke() && !shape_only(tool, brush)
}

const TAPER_PREVIEW_DIAMETER: f32 = 16.;
const STAMP_ROWS: u32 = 192;

#[test]
fn mapped_taper_strip_span_and_cap() {
    for (mode, fixed_widths, multiple) in [
        (TaperMode::Fixed, [1., 1.], 4.), (TaperMode::Fixed, [2., 5.], 15.),
        (TaperMode::Fixed, [200., 0.], 28.), (TaperMode::Auto, [1., 1.], 12.),
        (TaperMode::Off, [1., 1.], 12.), (TaperMode::Proportional, [2., 5.], 12.),
    ] {
        let taper = BrushTaper { mode, fixed_widths, proportional_shares: [0.25; 2], pointiness: 0.5 };
        assert_eq!(taper_preview_widths(&taper) * TAPER_PREVIEW_DIAMETER, 16. * multiple);
    }
}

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
        self.preview_key_with(purpose, self.brush_in_hand(), None)
    }
    pub(crate) fn preview_key_with(
        &self, purpose: StampPurpose, mut brush: BrushSnapshot, mut geometry: Option<StampGeometry>,
    ) -> PreviewKey {
        if matches!(purpose, StampPurpose::Swatch(_)) && brush.options.as_deref().and_then(|o| o.preview).is_some() {
            brush.diameter = 1.0;
            brush.opacity = 1.0;
            if !brush.active_picture_colors() {
                brush.color_rgba_linear = [1.0; 4];
            }
            if let Some(opts) = brush.options.as_mut() {
                let o = std::sync::Arc::make_mut(opts);
                o.tool_pairs = [None; 3];
                o.finger_pressure = [1.0; 3];
            }
            if let Some(g) = geometry.as_mut() { g.preview = crate::BrushPreview::at_size(16.); }
        }
        let document = self.engine().document();
        let paper = brush.needs_document_paper().then(|| {
            let surface = if matches!(purpose, StampPurpose::Swatch(_)) {
                layer_core::paper::reference_surface()
            } else {
                document.paper(document.working.target)
            };
            std::sync::Arc::new(surface)
        });
        (purpose, brush, paper, geometry, document.composition().color.space, document.composition().blend)
    }
    #[cfg(test)]
    pub(crate) fn stamp_request(&self) -> Result<(BrushStampRequest, f32), String> {
        self.stamp_request_for(self.preview_key(), self.state().brush.tool)
    }
    fn stamp_request_for(&self, key: PreviewKey, tool: Tool) -> Result<(BrushStampRequest, f32), String> {
        let (purpose, mut brush, paper, geometry, _, blend_space) = key;
        let ground = geometry.as_ref().and_then(|g| g.ground);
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
                brush.taper = brush.taper_for_input(false);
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
                let authored = brush.options.as_deref().and_then(|o| o.preview);
                swatch_frame = (swatch.bounds(), swatch.frame);
                let trim = |b: &mut BrushSnapshot, d: f32, factor: f32| {
                    let old = f32::from(b.shape.count.max(1));
                    b.shape.count = (old / factor).floor().clamp(old.min(2.0), old) as u8;
                    let rem = factor * f32::from(b.shape.count) / old;
                    if rem > 1.0 { b.spacing = (b.spacing.max(0.65 / d.max(1.0)) * rem).clamp(0.005, 10.0); }
                };
                let scale_fit = |brush: &mut BrushSnapshot, factor: f32| {
                    trim(brush, brush.diameter, factor);
                    if let Some(second) = brush.second_brush.as_mut() {
                        trim(&mut second.brush, brush.diameter * second.size_ratio as f32, factor);
                    }
                };
                let pad = matches!(purpose, StampPurpose::Pad);
                let stroke = |mut brush: BrushSnapshot, [scale, lift]: [f32; 2]| {
                    let canvas = [swatch.canvas[0], swatch.canvas[1] * scale];
                    let events = if let Some(p) = authored {
                        if let Some(mut dab) = prepare_authored_preview(&mut brush, p, canvas) {
                            dab.center.y += lift;
                            return Ok::<_, String>((brush, Vec::new(), vec![dab], None));
                        }
                        let mut ev = authored_swatch_events(p);
                        let [sx, sy] = [canvas[0] / crate::PROCREATE_PREVIEW_CANVAS[0], canvas[1] / 324.0];
                        for e in &mut ev {
                            e.surface_position.x *= sx;
                            e.surface_position.y = e.surface_position.y * sy + lift;
                        }
                        ev
                    } else {
                        let mut ev = swatch_stroke(&swatch.preview, &mut brush, canvas);
                        ev.iter_mut().for_each(|event| event.surface_position.y += lift);
                        ev
                    };
                    let shape_strength = shape_only(tool, &brush).then(|| {
                        if pad { ToolbarNumericBinding::BrushStrength.field(self.state()).map_or(1., |f| f.value) } else { 1. }
                    });
                    let max_dabs = BrushStampRequest::max_dabs_for(
                        &DabStyle::for_brush(&brush, StrokeTool::Brush), swatch.bounds(), swatch.frame, shape_strength, pad,
                    );
                    let mut attempts = 1;
                    loop {
                        let (resolved, points, mut dabs, share) = self
                            .engine()
                            .resolve_preview_stroke(&brush, &events, [1., 0., 0., 1., 0., 0.], 1., false, max_dabs)
                            .map_err(|e| e.to_string())?;
                        let Some(limit) = max_dabs else { return Ok::<_, String>((resolved, points, dabs, None)); };
                        if share.is_none() && dabs.len() <= limit {
                            return Ok::<_, String>((resolved, points, dabs, max_dabs));
                        }
                        if attempts == SWATCH_FIT_ATTEMPTS {
                            dabs.truncate(limit);
                            return Ok::<_, String>((resolved, points, dabs, max_dabs));
                        }
                        let est = dabs.len() as f32 / share.unwrap_or(1.0);
                        let factor = (est / (limit * 2 / 3) as f32).max(if attempts == 1 { 1.25 } else { 1.6 });
                        scale_fit(&mut brush, factor);
                        attempts += 1;
                    }
                };
                let mut placement = [1., 0.];
                let mut fit_brush = brush.clone();
                let sync_fit = |dst: &mut BrushSnapshot, src: &BrushSnapshot| {
                    (dst.spacing, dst.shape.count) = (src.spacing, src.shape.count);
                    if let (Some(d), Some(s)) = (dst.second_brush.as_mut(), src.second_brush.as_ref()) {
                        (d.brush.spacing, d.brush.shape.count) = (s.brush.spacing, s.brush.shape.count);
                    }
                };
                let (mut resolved, mut points, mut dabs, mut limit) = stroke(fit_brush.clone(), placement)?;
                sync_fit(&mut fit_brush, &resolved);
                for _ in 0..SWATCH_FIT_ATTEMPTS {
                    let Some(clear) = swatch.clear_of_text(&dabs, placement) else { break };
                    if clear[0] == placement[0] && resolved.is_stamp() {
                        let dy = clear[1] - placement[1];
                        for p in &mut points { p.position.y += dy; }
                        for d in &mut dabs { d.center.y += dy; }
                        break;
                    }
                    if let Some(cap) = limit && clear[0] < placement[0] {
                        let expected = dabs.len() as f32 * (placement[0] / clear[0]);
                        if expected > cap as f32 { scale_fit(&mut fit_brush, (expected / (cap * 3 / 4) as f32).max(1.0)); }
                    }
                    placement = clear;
                    (resolved, points, dabs, limit) = stroke(fit_brush.clone(), placement)?;
                    sync_fit(&mut fit_brush, &resolved);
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
        if matches!(purpose, StampPurpose::Pad) || style.has_active_picture_colors() {
            style.blend_space = blend_space;
        }
        style.paper = paper.map(|surface| layer_core::paper::PaperBinding { surface, target_offset: [0; 2] });
        let (extent, size) = match purpose {
            StampPurpose::Dab => ((bounds.max.x - bounds.min.x)/brush.diameter.max(0.01), [STAMP_ROWS; 2]),
            StampPurpose::Taper => (1., [(STAMP_ROWS as f32 * TAPER_STAMP[0] / TAPER_STAMP[1] / 4.).round() as u32 * 4, STAMP_ROWS]),
            StampPurpose::Swatch(_) | StampPurpose::Pad => (1., swatch_frame.1),
        };
        let colored_ground = ground.filter(|_| shape_strength.is_none() && brush.mixes_stamp_paint() && !brush.blends_wet_at_stroke());
        let pad = matches!(purpose, StampPurpose::Pad);
        Ok((BrushStampRequest { style, dabs, bounds, shape_strength, size, colored_ground, pad }, extent))
    }

    pub(crate) fn receive_brush_stamps(&mut self) {
        let context = self.state().toolbar_context();
        self.brush_stamps.ready.retain(|(owner, key, _, _)| key.0.kept(*owner, context));
        while let Some(result) = self.renderer_mut().take_brush_stamp() {
            let image = match result {
                Ok(image) => image,
                Err(error) => { self.brush_stamps.flight = None; self.brush_stamps.failure = Some(error.to_string()); return; }
            };
            if let Some((id, owner, key, extent, gesture)) = self.brush_stamps.flight.take_if(|(id, ..)| *id == image.request_id)
                && key.0.kept(owner, context) {
                self.brush_stamps.ready.retain(|(_, ready, _, _)| ready.0 != key.0);
                self.brush_stamps.ready.push((owner, key, gesture, BrushStamp {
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
        self.brush_pad_stamp_at(known_request, 0, 0)
    }

    pub fn brush_pad_stamp_at(&mut self, known_request: Option<u64>, now_ns: u64, period_ns: u64) -> Result<Option<BrushStamp>, String> {
        if self.state().brush_settings.is_none() { return Err("Brush Settings is closed".into()); }
        if !self.brush_editable() { return Ok(None); }
        let Some(pad) = self.brush_pad() else { return Ok(None) };
        let context = self.state().toolbar_context();
        let preview = self.tools.preview_of(self.state().brush.preset)?;
        let ground = self.state().palette.brush_pad_ground().linear_premultiplied();
        let key = self.preview_key_with(StampPurpose::Pad, self.shown_brush(), Some(pad.stamp(preview, ground)));
        if self.papers.active_assets_pending(true) && !self.papers.active_assets_failed(true) {
            self.receive_brush_stamps();
            if let Some(failure) = self.brush_stamps.failure.take() { return Err(failure); }
            return Ok(self.brush_stamps.ready.iter()
                .find(|(owner, ready_key, _, _)| pad_compatible(*owner, ready_key, context, &key))
                .map(|(_, _, _, stamp)| {
                    let mut out = stamp.clone();
                    out.pending = true;
                    out.view_scale = self.brush_document_scale();
                    out
                }));
        }
        self.stamp_for_at(context, key, known_request, self.state().brush.tool, now_ns, period_ns)
    }

    pub fn brush_pad_rest_deadline(&self, period_ns: u64) -> Option<u64> {
        let (gesture, _, last_ns, unchanged) = self.brush_stamps.pad_motion.as_ref()?;
        (self.active_pad_gesture() == Some(*gesture)
            && *unchanged < 2
            && period_ns > 0
            && self.brush_stamps.flight.is_some())
        .then(|| last_ns.saturating_add(period_ns))
    }

    fn active_pad_gesture(&self) -> Option<ContactId> {
        self.controls.active_settings.iter().find(|e| matches!(e.kind, control_offers::SettingEditKind::LiveBrush { .. } | control_offers::SettingEditKind::Setting { brush_preset: Some(_), .. })).map(|e| e.id)
            .or_else(|| self.controls.active_brush_curve.as_ref().map(|e| e.id))
    }

    fn pad_moving(&mut self, active_gesture: Option<ContactId>, key: &PreviewKey, now_ns: u64, period_ns: u64) -> bool {
        let Some(gesture) = active_gesture else {
            self.brush_stamps.pad_motion = None;
            self.brush_stamps.pad_dropped = false;
            return false;
        };
        match &mut self.brush_stamps.pad_motion {
            Some((g, last_key, last_ns, unchanged)) if *g == gesture && last_key == key => {
                if *unchanged < 2 && (period_ns == 0 || now_ns.saturating_sub(*last_ns) >= period_ns) {
                    *unchanged += 1;
                    *last_ns = now_ns;
                }
                *unchanged < 2
            }
            slot => {
                if slot.as_ref().is_some_and(|(g, _, _, _)| *g != gesture) { self.brush_stamps.pad_dropped = false; }
                *slot = Some((gesture, key.clone(), now_ns, 0));
                true
            }
        }
    }

    pub(crate) fn stamp_for(&mut self, context: ToolbarContext, key: PreviewKey, known_request: Option<u64>, tool: Tool) -> Result<Option<BrushStamp>, String> {
        self.stamp_for_at(context, key, known_request, tool, 0, 0)
    }

    fn stamp_for_at(&mut self, context: ToolbarContext, key: PreviewKey, known_request: Option<u64>, tool: Tool, now_ns: u64, period_ns: u64) -> Result<Option<BrushStamp>, String> {
        self.receive_brush_stamps();
        if let Some(failure) = self.brush_stamps.failure.take() { return Err(failure); }
        let strict_key = matches!(key.0, StampPurpose::Pad | StampPurpose::Swatch(_));
        let active_gesture = (key.0 == StampPurpose::Pad).then(|| self.active_pad_gesture()).flatten();
        let pad_moving = key.0 == StampPurpose::Pad && self.pad_moving(active_gesture, &key, now_ns, period_ns);
        if (key.0 == StampPurpose::Pad || self.brush_stamps.flight.is_none()) && self.brush_stamps.moving != pad_moving {
            self.brush_stamps.moving = pad_moving;
            self.renderer_mut().set_brush_stamp_moving(pad_moving);
        }
        let slot = self.brush_stamps.ready.iter().position(|(_, ready, _, _)| ready.0 == key.0);
        let keep_in_flight = pad_moving || self.brush_stamps.pad_dropped;
        let progress_ok = |owner: ToolbarContext, ready_key: &PreviewKey, ready_gesture: Option<ContactId>| {
            !strict_key
                || *ready_key == key
                || (keep_in_flight
                    && active_gesture.is_some()
                    && ready_gesture == active_gesture
                    && pad_compatible(owner, ready_key, context, &key))
        };
        let delivered = slot
            .and_then(|slot| self.brush_stamps.ready.get_mut(slot))
            .filter(|(owner, ready_key, ready_gesture, stamp)| !stamp.alpha.is_empty() && progress_ok(*owner, ready_key, *ready_gesture))
            .map(|(_, _, _, stamp)| { let alpha = std::mem::take(&mut stamp.alpha); BrushStamp { alpha, ..stamp.clone() } });
        if key.0 == StampPurpose::Pad && delivered.is_some() { self.brush_stamps.pad_dropped = false; }
        let ready = slot.and_then(|slot| self.brush_stamps.ready.get(slot));
        let matches_key = ready.is_some_and(|(_, k, _, _)| *k == key);
        let current = ready.is_some_and(|(_, _, _, stamp)|
            matches_key &&
            (known_request == Some(stamp.request_id) || delivered.as_ref().is_some_and(|d| d.request_id == stamp.request_id)));
        if let Some((_, o, k, _, g)) = self.brush_stamps.flight.as_ref() && k.0 == key.0 && !progress_ok(*o, k, *g) {
            if key.0 == StampPurpose::Pad && active_gesture.is_some() && !pad_moving && *g == active_gesture && pad_compatible(*o, k, context, &key) {
                self.brush_stamps.pad_dropped = true;
            }
            self.brush_stamps.flight = None;
            self.renderer_mut().cancel_brush_stamp();
        }
        if self.brush_stamps.flight.is_none() && !current {
            let (request, extent) = self.stamp_request_for(key.clone(), tool)?;
            let id = self.brush_stamps.next.wrapping_add(1);
            if self.renderer_mut().request_brush_stamp(id, &request).map_err(|e|e.to_string())? {
                self.brush_stamps.next = id;
                self.brush_stamps.flight = Some((id, context, key, extent, active_gesture));
            }
        }
        let fallback = slot
            .and_then(|slot| self.brush_stamps.ready.get(slot))
            .filter(|(_, _, _, stamp)| !strict_key || matches_key || known_request == Some(stamp.request_id))
            .map(|(_, _, _, stamp)| stamp.clone());
        Ok(delivered.or(fallback)
            .map(|mut stamp| { stamp.pending = !current; stamp.view_scale = self.brush_document_scale(); stamp }))
    }
}

fn pad_compatible(ready_owner: ToolbarContext, ready_key: &PreviewKey, context: ToolbarContext, key: &PreviewKey) -> bool {
    ready_owner == context
        && ready_key.0 == StampPurpose::Pad
        && key.0 == StampPurpose::Pad
        && ready_key.4 == key.4
        && ready_key.3.map(|g| (g.frame, g.ground)) == key.3.map(|g| (g.frame, g.ground))
        && ready_key.1.active_picture_colors() == key.1.active_picture_colors()
        && ready_key.1.mixes_stamp_paint() == key.1.mixes_stamp_paint()
        && ready_key.1.blends_wet_at_stroke() == key.1.blends_wet_at_stroke()
}

#[cfg(test)]
pub(crate) use tests::swatch_events;

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn swatch_events(preview: &crate::BrushPreview, lean: Option<f32>) -> Vec<layer_engine::PenEvent> {
        let mut events = swatch_stroke(preview, &mut BrushSnapshot::default(), crate::PROCREATE_PREVIEW_CANVAS);
        if let Some(l) = lean {
            for e in &mut events { e.tilt_radians = [l, 0.0]; e.flags.0 |= layer_engine::SampleFlags::MEASURED_TILT.0; }
        }
        events
    }

    #[test]
    fn v1_signed_pressure_interior_samples() {
        let mut worst = 0_f32;
        for (minimum, scale, expected) in [
            (0.1_f32, 0.4_f32, [0.18643472_f32, 0.64246535, 0.91856503]),
            (0.9, -0.4, [0.81356525, 0.35753462, 0.08143499]),
        ] {
            let events = authored_swatch_events(layer_core::StrokePreviewParams {
                pressure_min: minimum, pressure_scale: scale, ..Default::default()
            });
            assert_eq!(events.len(), 36);
            for (i, want) in [0usize, 10, 17].into_iter().zip(expected) {
                for j in [i, 35 - i] {
                    let actual = events[j].pressure;
                    eprintln!("scale {scale}, sample {j}, expected {want}, got {actual}");
                    worst = worst.max((actual - want).abs());
                }
            }
        }
        assert!(worst < 0.000002, "{worst}");
    }
}
