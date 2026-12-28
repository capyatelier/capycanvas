//! Shared GPU cursor geometry. Hosts never interpret brush math.
use crate::{Camera, NavigationMode};
use layer_core::BrushTip;
use layer_render::{CanvasRenderer, CursorSegment, Dab};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CanvasSystemCursor {
    Hidden,
    Grab,
    ZoomIn,
    ZoomOut,
    Crosshair,
    EwResize,
    Text,
}
impl CanvasSystemCursor {
    pub const fn new(navigation: Option<NavigationMode>, fill_threshold_drag: bool) -> Self {
        match (navigation, fill_threshold_drag) {
            (Some(NavigationMode::Pan), _) => Self::Grab,
            (Some(NavigationMode::Zoom), _) => Self::ZoomIn,
            (Some(NavigationMode::ZoomOut), _) => Self::ZoomOut,
            (Some(NavigationMode::Rotate | NavigationMode::PickLayer), _) => Self::Crosshair,
            (Some(NavigationMode::BrushSize | NavigationMode::BrushSizeFromSmallest | NavigationMode::BrushDiameter | NavigationMode::BrushDiameterFromSmallest), _)
            | (None | Some(NavigationMode::StraightLine), true) => Self::EwResize,
            (None | Some(NavigationMode::StraightLine), false) => Self::Hidden,
        }
    }

    pub const fn css_name(self) -> &'static str {
        match self {
            Self::Hidden => "none",
            Self::Grab => "grab",
            Self::ZoomIn => "zoom-in",
            Self::ZoomOut => "zoom-out",
            Self::Crosshair => "crosshair",
            Self::EwResize => "ew-resize",
            Self::Text => "text",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorShape {
    #[default]
    Automatic,
    None,
    Cross,
    Triangle,
    Dot,
    SinglePixelDot,
    Sight,
    Tool,
}
impl CursorShape {
    pub const CHOICES: [Self; 8] = [
        Self::Automatic,
        Self::None,
        Self::Cross,
        Self::Triangle,
        Self::Dot,
        Self::SinglePixelDot,
        Self::Sight,
        Self::Tool,
    ];

    pub const fn icon(self) -> &'static str {
        match self {
            Self::Automatic => "taper-auto",
            Self::None => "cursor-none",
            Self::Cross => "cursor-cross",
            Self::Triangle => "cursor-triangle",
            Self::Dot => "cursor-dot",
            Self::SinglePixelDot => "cursor-single-pixel-dot",
            Self::Sight => "cursor-sight",
            Self::Tool => "cursor-tool",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushOutline {
    Always,
    #[default]
    HideWhilePainting,
    Never,
}
impl BrushOutline {
    pub const CHOICES: [Self; 3] = [Self::Always, Self::HideWhilePainting, Self::Never];

    pub const fn icon(self) -> &'static str {
        match self {
            Self::Always => "brush-outline-always",
            Self::HideWhilePainting => "brush-outline-hide-while-painting",
            Self::Never => "brush-outline-never",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LegacyCursor {
    BrushSize,
    BrushSizeCross,
    Cross,
    Dot,
    None,
    Triangle,
    SinglePixelDot,
    Sight,
    BrushSizeDot,
    BrushSizeSinglePixelDot,
    Tool,
    ToolBrushSize,
}
impl LegacyCursor {
    const fn shape(self) -> CursorShape {
        match self {
            Self::BrushSize | Self::None => CursorShape::None,
            Self::BrushSizeCross | Self::Cross => CursorShape::Cross,
            Self::BrushSizeDot | Self::Dot => CursorShape::Dot,
            Self::BrushSizeSinglePixelDot | Self::SinglePixelDot => CursorShape::SinglePixelDot,
            Self::ToolBrushSize | Self::Tool => CursorShape::Tool,
            Self::Triangle => CursorShape::Triangle,
            Self::Sight => CursorShape::Sight,
        }
    }

    const fn outline(self, hide_while_painting: bool) -> BrushOutline {
        let brush_size = matches!(
            self,
            Self::BrushSize | Self::BrushSizeCross | Self::BrushSizeDot | Self::BrushSizeSinglePixelDot | Self::ToolBrushSize
        );
        match (brush_size, hide_while_painting) {
            (false, _) => BrushOutline::Never,
            (true, true) => BrushOutline::HideWhilePainting,
            (true, false) => BrushOutline::Always,
        }
    }

    pub(crate) const fn mirror(shape: CursorShape, outline: BrushOutline) -> (Self, bool) {
        match outline {
            BrushOutline::Never => (
                match shape {
                    CursorShape::Automatic | CursorShape::None => Self::None,
                    CursorShape::Cross => Self::Cross,
                    CursorShape::Triangle => Self::Triangle,
                    CursorShape::Dot => Self::Dot,
                    CursorShape::SinglePixelDot => Self::SinglePixelDot,
                    CursorShape::Sight => Self::Sight,
                    CursorShape::Tool => Self::Tool,
                },
                false,
            ),
            BrushOutline::Always | BrushOutline::HideWhilePainting => (
                match shape {
                    CursorShape::Automatic | CursorShape::None | CursorShape::Triangle => Self::BrushSize,
                    CursorShape::Cross | CursorShape::Sight => Self::BrushSizeCross,
                    CursorShape::Dot => Self::BrushSizeDot,
                    CursorShape::SinglePixelDot => Self::BrushSizeSinglePixelDot,
                    CursorShape::Tool => Self::ToolBrushSize,
                },
                matches!(outline, BrushOutline::HideWhilePainting),
            ),
        }
    }

    pub(crate) fn adopt(saved: &mut serde_json::Value) {
        let Some(saved) = saved.as_object_mut() else { return };
        let Some(legacy) = saved.get("cursor").and_then(|value| Self::deserialize(value).ok()) else { return };
        let hide = saved.get("hide_cursor_while_drawing").and_then(serde_json::Value::as_bool).unwrap_or(true);
        if saved.get("cursor_shape").is_none_or(|value| CursorShape::deserialize(value).is_err()) {
            saved.insert("cursor_shape".into(), serde_json::to_value(legacy.shape()).unwrap());
        }
        if saved.get("brush_outline").is_none_or(|value| BrushOutline::deserialize(value).is_err()) {
            saved.insert("brush_outline".into(), serde_json::to_value(legacy.outline(hide)).unwrap());
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct CanvasCursor {
    /// Logical coordinates, independent of device pixel ratio.
    pub center: [f32; 2],
    pub mode: CursorShape,
    /// GPU presentation shared by native and Web hosts.
    pub segments: Vec<CursorSegment>,
}

#[derive(Default)]
pub(crate) struct Cursor {
    pub event: Option<layer_engine::PenEvent>,
    pub hover: layer_engine::DabGenerator,
    pub origin_ns: u64,
}
impl Cursor {
    pub fn place(&mut self, event: Option<layer_engine::PenEvent>) {
        if self.event.is_none() {
            self.origin_ns = event.map_or(0, |e| e.timestamp_ns);
        }
        if event.is_none() {
            self.hover.reset();
        }
        self.event = event;
    }
    #[allow(clippy::too_many_arguments)]
    pub fn view<R: CanvasRenderer>(
        renderer: &R,
        tip: &BrushTip,
        corner: Option<f32>,
        dabs: &[Dab],
        camera: &Camera,
        scale: f32,
        marker: CursorShape,
        icon: &'static str,
        view: &mut CanvasCursor,
    ) {
        view.mode = marker;
        let [cx, cy] = view.center;
        if marker == CursorShape::Tool && let Some(marker) = layer_render::tool_cursor_marker(icon) {
            let [x, y] = layer_render::TOOL_CURSOR_HOTSPOTS[marker as usize - 7];
            let from = [cx - x - 2., cy - y - 2.];
            view.segments.push(CursorSegment {
                from,
                to: from.map(|v| v + 20.),
                distance: 0.,
                marker,
                scale: 1.,
            });
        }
        match marker {
            CursorShape::Cross => {
                view.mark([cx, cy], 5.0, 4.0, scale);
            }
            CursorShape::Dot => {
                view.mark([cx, cy], 1.5, 4.0, scale);
            }
            CursorShape::SinglePixelDot => {
                // Snap to one physical pixel, including fractional host scale.
                let x = (cx * scale).floor() / scale;
                let y = (cy * scale).floor() / scale;
                view.segments.push(CursorSegment {
                    from: [x, y],
                    to: [x + 1.0 / scale, y + 1.0 / scale],
                    distance: 0.0,
                    marker: 2.0,
                    scale: 1.0,
                });
            }
            CursorShape::Sight => {
                view.mark([cx, cy], 7.0, 5.0, scale);
            }
            CursorShape::Triangle => {
                view.segments.push(CursorSegment {
                    from: [cx, cy],
                    to: [cx + 10.0, cy + 14.0],
                    distance: 0.0,
                    marker: 3.0,
                    scale: 1.0,
                });
            }
            CursorShape::Automatic | CursorShape::None | CursorShape::Tool => {}
        }
        let [a, b, c, d, tx, ty] = camera.document_to_surface().map(|v| v / scale);
        let marker_count = view.segments.len();
        for dab in dabs {
            let [cos, sin] = dab.rotation;
            let x = dab.radii[0] * dab.texture_sign[0];
            let y = dab.radii[1] * dab.texture_sign[1];
            let transform = [
                (a * cos + c * sin) * x,
                (b * cos + d * sin) * x,
                (-a * sin + c * cos) * y,
                (-b * sin + d * cos) * y,
                a * dab.center.x + c * dab.center.y + tx,
                b * dab.center.x + d * dab.center.y + ty,
            ];
            let [a, b, c, d, tx, ty] = transform;
            if let Some(corner) = corner {
                let rim = corner * dab.radii[0].min(dab.radii[1]);
                let x = 1. - rim / dab.radii[0].max(0.005);
                let y = 1. - rim / dab.radii[1].max(0.005);
                view.contour([[-1.,-y],[-x,-1.],[x,-1.],[1.,-y],[1.,y],[x,1.],[-x,1.],[-1.,y]]
                    .into_iter().map(|[x,y]|[a*x+c*y+tx,b*x+d*y+ty]), false);
                continue;
            }
            match tip {
                BrushTip::AnalyticEllipse => {
                    let rx = a.hypot(b);
                    let ry = c.hypot(d);
                    // At most 0.1px chord error, independent of zoom/pressure.
                    let count = (std::f32::consts::PI * (rx.max(ry) / 0.2).sqrt())
                        .ceil()
                        .clamp(24.0, 1024.0) as usize;
                    let points = (0..count).map(|i| {
                        let (sin, cos) =
                            (i as f32 * std::f32::consts::TAU / count as f32).sin_cos();
                        [a * cos + c * sin + tx, b * cos + d * sin + ty]
                    });
                    view.contour(points, false);
                }
                BrushTip::Mask(id) => {
                    if let Some(contours) = renderer.tip_outline(id) {
                        for contour in contours {
                            let points = contour
                                .iter()
                                .map(|&[x, y]| [a * x + c * y + tx, b * x + d * y + ty]);
                            view.contour(points, false);
                        }
                    }
                }
                BrushTip::Masks { assets, .. } => {
                    if let Some(id) = assets.first()
                        && let Some(contours) = renderer.tip_outline(id)
                    {
                        for contour in contours {
                            let points = contour
                                .iter()
                                .map(|&[x, y]| [a * x + c * y + tx, b * x + d * y + ty]);
                            view.contour(points, false);
                        }
                    }
                }
            }
        }
        view.segments.rotate_left(marker_count);
    }
}

impl CanvasCursor {
    pub(crate) fn cancel(&mut self, scale: f32) {
        self.mark(self.center, 8.0, 6.0, scale);
    }
    fn mark(&mut self, center: [f32; 2], radius: f32, marker: f32, scale: f32) {
        // Align the one-point dark stroke to physical pixels. One composite
        // primitive keeps the pale surround out of intersections and the dot.
        let width = scale.round().max(1.0);
        let center = center.map(|v| ((v * scale).floor() + (width % 2.0) * 0.5) / scale);
        self.segments.push(CursorSegment {
            from: center.map(|v| v - radius),
            to: center.map(|v| v + radius),
            distance: 0.0,
            marker,
            scale: 1.0,
        });
    }
    fn line(&mut self, from: [f32; 2], to: [f32; 2], distance: f32, marker: bool) {
        self.segments.push(CursorSegment {
            from,
            to,
            distance,
            marker: f32::from(marker),
            scale: 1.0,
        });
    }
    fn contour(&mut self, mut points: impl Iterator<Item = [f32; 2]>, marker: bool) {
        let Some(first) = points.next() else {
            return;
        };
        let mut from = first;
        let mut distance = 0.0;
        for to in points.chain(std::iter::once(first)) {
            self.line(from, to, distance, marker);
            distance += (to[0] - from[0]).hypot(to[1] - from[1]);
            from = to;
        }
    }
}
