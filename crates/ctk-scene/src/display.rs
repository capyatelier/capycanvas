use std::any::TypeId;
use std::collections::HashSet;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use crate::CornerCurve;
use crate::geometry::{FontFamilyKind, Radii, Rect, Size, TextStyle, TextWrap, fnv1a_bytes};
use crate::property::{
    ClipId, ClipShape, ClipTree, EffectId, EffectTree, NodeId, ScrollId, ScrollTree, TransformId,
    TransformTree,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Color(pub [f32; 4]);

impl Color {
    pub const TRANSPARENT: Self = Self([0.0, 0.0, 0.0, 0.0]);
    pub const WHITE: Self = Self([1.0, 1.0, 1.0, 1.0]);
    pub const fn rgba(r: f32, g: f32, b: f32, a: f32) -> Self { Self([r, g, b, a]) }

    pub fn from_rgb_u8(rgb: [u8; 3], alpha: f32) -> Self {
        Self([f32::from(rgb[0]) / 255.0, f32::from(rgb[1]) / 255.0, f32::from(rgb[2]) / 255.0, alpha])
    }

    pub const fn with_alpha(self, alpha: f32) -> Self { Self([self.0[0], self.0[1], self.0[2], alpha]) }
    pub const fn to_array(self) -> [f32; 4] { self.0 }

    pub fn to_hex_rgb(self) -> String {
        let [r, g, b] = [0, 1, 2].map(|i| (self.0[i].clamp(0.0, 1.0) * 255.0).round() as u8);
        format!("#{r:02X}{g:02X}{b:02X}")
    }

    pub fn alpha_over(self, overlay: Self, overlay_alpha: f32) -> Self {
        let (oa, ba) = (overlay_alpha.clamp(0.0, 1.0), self.0[3].clamp(0.0, 1.0));
        let out_a = oa + ba * (1.0 - oa);
        if out_a <= 1e-6 { return Self::TRANSPARENT; }
        let inv = 1.0 / out_a;
        Self([
            (overlay.0[0] * oa + self.0[0] * ba * (1.0 - oa)) * inv,
            (overlay.0[1] * oa + self.0[1] * ba * (1.0 - oa)) * inv,
            (overlay.0[2] * oa + self.0[2] * ba * (1.0 - oa)) * inv,
            out_a,
        ])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    #[default]
    Squircle,
    Circle,
    Superellipse,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GlassMode {
    #[default]
    CanvasBlur,
    ElevatedBlur,
}

impl GlassMode {
    pub fn elevated(self) -> Self {
        Self::ElevatedBlur
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContrastSide {
    Lighter,
    Darker,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepDirection {
    TowardInk,
    AwayFromInk,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StepMode {
    Probed,
    Fixed,
    SurroundOnly,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ContrastStep {
    pub magnitude: f32,
    pub prefer: StepDirection,
    pub mode: StepMode,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassContrast {
    pub ink: f32,
    pub side: ContrastSide,
    pub gap: f32,
    pub floor: f32,
    pub headroom: f32,
    pub chroma_falloff: f32,
    pub chroma_cut: f32,
    pub step: Option<ContrastStep>,
}

impl GlassContrast {
    pub fn rule(&self) -> [f32; 4] {
        let side = match self.side {
            ContrastSide::Lighter => 1.0,
            ContrastSide::Darker => -1.0,
        };
        let step = self.step.map_or(0.0, |step| match step.prefer {
            StepDirection::TowardInk => step.magnitude,
            StepDirection::AwayFromInk => -step.magnitude,
        });
        [self.ink, side * self.gap, self.floor, step]
    }

    pub fn options(&self) -> [f32; 4] {
        let kind = match self.step.map(|step| step.mode) {
            Some(StepMode::Fixed) => 2.0,
            Some(StepMode::SurroundOnly) => 3.0,
            _ => 1.0,
        };
        [self.chroma_falloff, kind, self.chroma_cut, self.headroom]
    }

    pub fn probes(&self) -> bool {
        self.step.is_some_and(|step| step.mode == StepMode::Probed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomNodeId(u32);

impl CustomNodeId {
    pub fn allocate() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

pub const MAX_CUSTOM_PARAM_BYTES: usize = 64;
pub const WHITE_TEXTURE: u64 = u64::MAX;

pub struct ParamWriter<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> ParamWriter<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self { Self { buf, pos: 0 } }
    pub fn write_u8(&mut self, value: u8) { self.write_bytes(&[value]); }
    pub fn write_u32(&mut self, value: u32) { self.write_bytes(&value.to_le_bytes()); }
    pub fn write_i32(&mut self, value: i32) { self.write_bytes(&value.to_le_bytes()); }
    pub fn write_f32(&mut self, value: f32) { self.write_bytes(&value.to_le_bytes()); }
    pub fn write_f32_array<const N: usize>(&mut self, values: [f32; N]) { for v in values { self.write_f32(v); } }
    pub fn finish(self) -> usize { self.pos }

    pub fn write_bytes(&mut self, src: &[u8]) {
        let end = self.pos + src.len();
        assert!(end <= self.buf.len(), "CustomParamData exceeded buffer capacity");
        self.buf[self.pos..end].copy_from_slice(src);
        self.pos = end;
    }
}

pub struct ParamReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> ParamReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self { Self { buf, pos: 0 } }
    pub fn read_u8(&mut self) -> Option<u8> { Some(self.read_bytes::<1>()?[0]) }
    pub fn read_u32(&mut self) -> Option<u32> { Some(u32::from_le_bytes(self.read_bytes::<4>()?)) }
    pub fn read_i32(&mut self) -> Option<i32> { Some(i32::from_le_bytes(self.read_bytes::<4>()?)) }
    pub fn read_f32(&mut self) -> Option<f32> { Some(f32::from_le_bytes(self.read_bytes::<4>()?)) }

    pub fn read_f32_array<const N: usize>(&mut self) -> Option<[f32; N]> {
        let mut out = [0.0; N];
        for slot in &mut out { *slot = self.read_f32()?; }
        Some(out)
    }

    pub fn read_bytes<const N: usize>(&mut self) -> Option<[u8; N]> {
        let end = self.pos.checked_add(N)?;
        let slice = self.buf.get(self.pos..end)?;
        self.pos = end;
        slice.try_into().ok()
    }
}

pub trait CustomParamData: 'static + Sized {
    fn encode_params(&self, dst: &mut [u8]) -> usize;
    fn decode_params(src: &[u8]) -> Option<Self>;
}

impl CustomParamData for () {
    fn encode_params(&self, _dst: &mut [u8]) -> usize { 0 }
    fn decode_params(src: &[u8]) -> Option<Self> { src.is_empty().then_some(()) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomParams {
    type_id: Option<TypeId>,
    len: u8,
    bytes: [u8; MAX_CUSTOM_PARAM_BYTES],
}

impl Default for CustomParams {
    fn default() -> Self { Self::EMPTY }
}

impl CustomParams {
    pub const EMPTY: Self = Self { type_id: None, len: 0, bytes: [0; MAX_CUSTOM_PARAM_BYTES] };

    pub fn encode<T: CustomParamData>(value: &T) -> Self {
        let mut bytes = [0u8; MAX_CUSTOM_PARAM_BYTES];
        let len = value.encode_params(&mut bytes);
        assert!(len <= MAX_CUSTOM_PARAM_BYTES, "CustomParamData encoded length {len} exceeds {MAX_CUSTOM_PARAM_BYTES} bytes");
        Self { type_id: Some(TypeId::of::<T>()), len: len as u8, bytes }
    }

    pub fn decode<T: CustomParamData>(&self) -> Option<T> {
        (self.type_id == Some(TypeId::of::<T>())).then(|| T::decode_params(self.as_bytes())).flatten()
    }

    pub const fn is_empty(&self) -> bool { self.type_id.is_none() }
    pub const fn len(&self) -> usize { self.len as usize }
    pub fn as_bytes(&self) -> &[u8] { &self.bytes[..usize::from(self.len)] }
    pub const fn type_id(&self) -> Option<TypeId> { self.type_id }
    pub fn content_hash(&self) -> u64 { fnv1a_bytes(self.as_bytes()) }
}

#[derive(Clone, Debug, PartialEq)]
pub struct CustomDraw {
    pub node: CustomNodeId,
    pub rect: Rect,
    pub cache_key: Option<u64>,
    pub cache_group: u32,
    pub params: CustomParams,
    pub extra: Option<Arc<[u8]>>,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
}

#[derive(Clone, Copy, Eq)]
pub struct IconId(&'static str);

impl IconId {
    pub const fn from_static(name: &'static str) -> Self { Self(name) }
    pub const fn as_str(self) -> &'static str { self.0 }

    pub fn intern(name: &str) -> Self {
        static INTERNER: OnceLock<RwLock<HashSet<&'static str>>> = OnceLock::new();
        let table = INTERNER.get_or_init(|| RwLock::new(HashSet::new()));
        if let Ok(guard) = table.read() && let Some(&existing) = guard.get(name) {
            return Self(existing);
        }
        let mut guard = table.write().unwrap_or_else(|e| e.into_inner());
        if let Some(&existing) = guard.get(name) {
            return Self(existing);
        }
        let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
        guard.insert(leaked);
        Self(leaked)
    }
}

impl PartialEq for IconId {
    fn eq(&self, other: &Self) -> bool {
        (std::ptr::eq(self.0.as_ptr(), other.0.as_ptr()) && self.0.len() == other.0.len()) || self.0 == other.0
    }
}
impl Hash for IconId {
    fn hash<H: Hasher>(&self, state: &mut H) { self.0.hash(state); }
}
impl fmt::Debug for IconId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.debug_tuple("IconId").field(&self.0).finish() }
}
impl fmt::Display for IconId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(self.0) }
}
impl AsRef<str> for IconId {
    fn as_ref(&self) -> &str { self.0 }
}
impl From<&'static str> for IconId {
    fn from(name: &'static str) -> Self { Self::from_static(name) }
}

pub const MAX_GRADIENT_STOPS: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GradientStop {
    pub offset: f32,
    pub color: [f32; 4],
}

impl GradientStop {
    pub const fn new(offset: f32, color: [f32; 4]) -> Self { Self { offset, color } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GradientStops {
    stops: [GradientStop; MAX_GRADIENT_STOPS],
    len: u8,
}

impl GradientStops {
    pub fn from_slice(src: &[GradientStop]) -> Self {
        let count = src.len().min(MAX_GRADIENT_STOPS);
        let mut stops = [GradientStop::new(0.0, [0.0; 4]); MAX_GRADIENT_STOPS];
        stops[..count].copy_from_slice(&src[..count]);
        stops[..count].sort_by(|a, b| a.offset.total_cmp(&b.offset));
        Self { stops, len: count as u8 }
    }

    pub const fn two(start_color: [f32; 4], end_color: [f32; 4]) -> Self {
        let mut stops = [GradientStop::new(0.0, [0.0; 4]); MAX_GRADIENT_STOPS];
        stops[0] = GradientStop::new(0.0, start_color);
        stops[1] = GradientStop::new(1.0, end_color);
        Self { stops, len: 2 }
    }

    pub fn as_slice(&self) -> &[GradientStop] { &self.stops[..usize::from(self.len)] }
    pub const fn len(&self) -> usize { self.len as usize }
    pub const fn is_empty(&self) -> bool { self.len == 0 }

    fn multiply_alpha(&mut self, factor: f32) {
        for stop in &mut self.stops[..usize::from(self.len)] { stop.color[3] *= factor; }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FillStyle {
    Linear { start: [f32; 2], end: [f32; 2], stops: GradientStops },
    Radial { center: [f32; 2], radius: f32, stops: GradientStops },
    Checker { tile_size: f32, color_a: [f32; 4], color_b: [f32; 4] },
}

impl FillStyle {
    pub const fn linear(start: [f32; 2], end: [f32; 2], stops: GradientStops) -> Self { Self::Linear { start, end, stops } }
    pub const fn radial(center: [f32; 2], radius: f32, stops: GradientStops) -> Self { Self::Radial { center, radius, stops } }
    pub const fn checker(tile_size: f32, color_a: [f32; 4], color_b: [f32; 4]) -> Self { Self::Checker { tile_size, color_a, color_b } }

    fn multiply_alpha(&mut self, factor: f32) {
        match self {
            Self::Linear { stops, .. } | Self::Radial { stops, .. } => stops.multiply_alpha(factor),
            Self::Checker { color_a, color_b, .. } => { color_a[3] *= factor; color_b[3] *= factor; }
        }
    }

    pub fn linear_angle(angle_rad: f32, stops: GradientStops) -> Self {
        let (dx, dy) = (angle_rad.cos(), angle_rad.sin());
        let half = 0.5 * (dx.abs() + dy.abs());
        Self::Linear { start: [0.5 - dx * half, 0.5 - dy * half], end: [0.5 + dx * half, 0.5 + dy * half], stops }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FillQuad {
    pub rect: Rect,
    pub radii: Radii,
    pub shape: ShapeKind,
    pub fill: FillStyle,
    pub border_color: [f32; 4],
    pub border_width: f32,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StrokeAlign {
    #[default]
    Inside,
    Center,
    Outside,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PolylineVertex {
    pub pos: [f32; 2],
    pub width: f32,
    pub color: [f32; 4],
    pub cubic_cap_depth: Option<f32>,
}

impl PolylineVertex {
    pub const fn new(pos: [f32; 2], width: f32, color: [f32; 4]) -> Self {
        Self { pos, width, color, cubic_cap_depth: None }
    }

    pub fn bounds_radius(&self) -> f32 {
        let radius = self.width.max(0.0) * 0.5;
        self.cubic_cap_depth.map_or(radius, |depth| radius.hypot(depth))
    }

    pub fn with_cubic_cap(mut self, handle_length: f32) -> Self {
        self.cubic_cap_depth = Some(0.75 * handle_length.max(0.0));
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowCutout {
    pub rect: Rect,
    pub radii: Radii,
    pub shape: ShapeKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextTruncate {
    #[default]
    None,
    Ellipsis,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextAlign {
    #[default]
    Start,
    Center,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PositionedGlyph {
    pub glyph_id: u16,
    pub font_index: u32,
    pub size_px: f32,
    pub x: f32,
    pub y: f32,
    pub is_color: bool,
}

pub fn f32_key(v: f32) -> u32 { if v == 0.0 { 0 } else { v.to_bits() } }

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum TextBaseline {
    #[default]
    Natural,
    ControlCenter,
    FromTop(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub glyph_fragment: bool,
    pub rotation: crate::Rotation,
    pub baseline: TextBaseline,
    pub text_key: u64,
    pub text: Arc<str>,
    pub rect: Rect,
    pub font_size: f32,
    pub font_weight: f32,
    pub family: FontFamilyKind,
    pub wrap: TextWrap,
    pub tabular_nums: bool,
    pub line_height: Option<f32>,
    pub color: [f32; 4],
    pub align: TextAlign,
    pub max_lines: Option<u32>,
    pub truncate: TextTruncate,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
}

impl TextRun {
    pub fn new(
        text: impl Into<Arc<str>>,
        rect: Rect,
        font_size: f32,
        color: [f32; 4],
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    ) -> Self {
        let text: Arc<str> = text.into();
        let text_key = fnv1a_bytes(text.as_bytes());
        Self {
            glyph_fragment: false,
            rotation: crate::Rotation::IDENTITY,
            baseline: TextBaseline::Natural,
            text_key,
            text,
            rect,
            font_size,
            font_weight: 400.0,
            family: FontFamilyKind::SansSerif,
            wrap: TextWrap::Word,
            tabular_nums: false,
            line_height: None,
            color,
            align: TextAlign::Start,
            max_lines: None,
            truncate: TextTruncate::None,
            transform,
            clip,
            effect,
        }
    }

    pub fn with_weight(mut self, weight: f32) -> Self { self.font_weight = weight; self }
    pub fn with_family(mut self, family: FontFamilyKind) -> Self { self.family = family; self }
    pub fn with_wrap(mut self, wrap: TextWrap) -> Self { self.wrap = wrap; self }
    pub fn with_tabular_nums(mut self, tabular_nums: bool) -> Self { self.tabular_nums = tabular_nums; self }
    pub fn with_line_height(mut self, line_height: Option<f32>) -> Self { self.line_height = line_height; self }
    pub fn with_control_line(mut self, line_height: f32) -> Self {
        self.line_height = Some(line_height / self.font_size.max(1.0));
        self.baseline = TextBaseline::ControlCenter;
        self
    }
    pub fn with_align(mut self, align: TextAlign) -> Self { self.align = align; self }
    pub fn with_max_lines(mut self, max_lines: Option<u32>) -> Self { self.max_lines = max_lines; self }
    pub fn with_truncate(mut self, truncate: TextTruncate) -> Self { self.truncate = truncate; self }

    pub const fn style(&self) -> TextStyle {
        TextStyle {
            font_size: self.font_size,
            font_weight: self.font_weight,
            family: self.family,
            wrap: self.wrap,
            tabular_nums: self.tabular_nums,
            line_height: self.line_height,
        }
    }
}

pub use crate::surfaces::{
    CanvasSurfacePlan, SteerKey, SurfaceDecision, SurfaceEntry, SurfaceId, SurfaceOwner, SurfacePress,
    decide_surfaces,
};

#[derive(Clone, Debug, PartialEq)]
pub enum PathSegment {
    Move([f32; 2]), Line([f32; 2]), Cubic([[f32; 2]; 3]), Close,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PathMask {
    pub fill: Vec<PathSegment>,
    pub subtract: Vec<PathSegment>,
}

impl PathMask {
    pub fn contains(&self, point: [f32; 2]) -> bool {
        contour_winding(&self.fill, point) != 0 && contour_winding(&self.subtract, point) == 0
    }
}

fn edge_winding(a: [f32; 2], b: [f32; 2], p: [f32; 2]) -> i32 {
    let cross = (b[0] - a[0]) * (p[1] - a[1]) - (p[0] - a[0]) * (b[1] - a[1]);
    if a[1] <= p[1] { i32::from(b[1] > p[1] && cross > 0.0) } else { -i32::from(b[1] <= p[1] && cross < 0.0) }
}

fn contour_winding(segments: &[PathSegment], point: [f32; 2]) -> i32 {
    let (mut winding, mut start, mut cur) = (0, None, [0.0; 2]);
    for seg in segments {
        match *seg {
            PathSegment::Move(to) => {
                if let Some(s) = start && cur != s { winding += edge_winding(cur, s, point); }
                (start, cur) = (Some(to), to);
            }
            PathSegment::Line(to) => { winding += edge_winding(cur, to, point); cur = to; }
            PathSegment::Cubic([c1, c2, to]) => {
                let (p0, mut prev) = (cur, cur);
                for step in 1..=12 {
                    let (t, u) = (step as f32 / 12.0, 1.0 - step as f32 / 12.0);
                    let next = [0, 1].map(|a| u*u*u*p0[a] + 3.0*u*u*t*c1[a] + 3.0*u*t*t*c2[a] + t*t*t*to[a]);
                    winding += edge_winding(prev, next, point);
                    prev = next;
                }
                cur = to;
            }
            PathSegment::Close => if let Some(s) = start.take() && cur != s { winding += edge_winding(cur, s, point); cur = s; },
        }
    }
    if let Some(s) = start && cur != s { winding += edge_winding(cur, s, point); }
    winding
}

#[derive(Clone, Debug, PartialEq)]
pub struct MaskTriangle {
    pub points: [f32; 6],
    pub exterior: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum DrawCmd {
    QuadSdf {
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        fill: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    Popover {
        outline: PopupOutline, background_clip: BackgroundClip,
        fill: [f32; 4], border_color: [f32; 4], border_width: f32,
        glass: Option<GlassMode>, contrast: Option<GlassContrast>,
        transform: TransformId, clip: Option<ClipId>, effect: EffectId,
    },
    ShadowSdf {
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        color: [f32; 4],
        offset: [f32; 2],
        blur_radius: f32,
        spread: f32,
        cutout: Option<ShadowCutout>,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    GlassPanel {
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        tint: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        mode: GlassMode,
        contrast: Option<GlassContrast>,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    GlassPath {
        rect: Rect, origin: [f32; 2], path: Arc<PathMask>, backdrop: Option<Arc<[MaskTriangle]>>,
        tint: [f32; 4], contrast: Option<GlassContrast>, mode: GlassMode, transform: TransformId, clip: Option<ClipId>, effect: EffectId,
    },
    FillQuad(Box<FillQuad>),
    StrokeQuad {
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        color: [f32; 4],
        width: f32,
        offset: f32,
        align: StrokeAlign,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    RingArc {
        center: [f32; 2],
        radius: f32,
        thickness: f32,
        start_angle: f32,
        sweep_angle: f32,
        round_caps: bool,
        align: StrokeAlign,
        color: [f32; 4],
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    GlassArc {
        center: [f32; 2],
        radius: f32,
        thickness: f32,
        start_angle: f32,
        sweep_angle: f32,
        round_caps: bool,
        align: StrokeAlign,
        tint: [f32; 4],
        contrast: Option<GlassContrast>,
        mode: GlassMode,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    GlassRail {
        rect: Rect,
        center_x: f32,
        travel_y: [f32; 2],
        thumb_half_extents: [f32; 2],
        scale: f32,
        tapered: bool,
        thumb_transform: TransformId,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    ConcaveFillet {
        rect: Rect,
        radii: Radii,
        shape: ShapeKind,
        fill: [f32; 4],
        border_color: [f32; 4],
        border_width: f32,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    StepArea {
        rect: Rect, heights: Arc<[f32]>, color: [f32; 4],
        transform: TransformId, clip: Option<ClipId>, effect: EffectId,
    },
    Polyline {
        vertices: Arc<[PolylineVertex]>,
        closed: bool,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    GlyphRun {
        glyphs: Vec<PositionedGlyph>,
        color: [f32; 4],
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    TextRun(TextRun),
    Image {
        rect: Rect,
        rotation: crate::Rotation,
        uv: [f32; 4],
        texture_id: u64,
        tint: [f32; 4],
        radii: Radii,
        cutout: bool,
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    Icon {
        rect: Rect,
        rotation: crate::Rotation,
        icon: IconId,
        tint: [f32; 4],
        transform: TransformId,
        clip: Option<ClipId>,
        effect: EffectId,
    },
    Custom(CustomDraw),
}

macro_rules! command_properties {
    ($command:expr, $($borrow:tt)+) => {
        match $command {
            Self::QuadSdf { transform, clip, effect, .. }
            | Self::Popover { transform, clip, effect, .. }
            | Self::ShadowSdf { transform, clip, effect, .. }
            | Self::GlassPanel { transform, clip, effect, .. }
            | Self::GlassPath { transform, clip, effect, .. }
            | Self::StrokeQuad { transform, clip, effect, .. }
            | Self::RingArc { transform, clip, effect, .. }
            | Self::GlassArc { transform, clip, effect, .. }
            | Self::GlassRail { transform, clip, effect, .. }
            | Self::ConcaveFillet { transform, clip, effect, .. }
            | Self::StepArea { transform, clip, effect, .. }
            | Self::Polyline { transform, clip, effect, .. }
            | Self::GlyphRun { transform, clip, effect, .. }
            | Self::Image { transform, clip, effect, .. }
            | Self::Icon { transform, clip, effect, .. } => (transform, clip, effect),
            Self::FillQuad(fill) => ($($borrow)+ fill.transform, $($borrow)+ fill.clip, $($borrow)+ fill.effect),
            Self::TextRun(run) => ($($borrow)+ run.transform, $($borrow)+ run.clip, $($borrow)+ run.effect),
            Self::Custom(draw) => ($($borrow)+ draw.transform, $($borrow)+ draw.clip, $($borrow)+ draw.effect),
        }
    };
}

impl DrawCmd {
    pub fn multiply_alpha(&mut self, factor: f32) {
        match self {
            Self::QuadSdf { fill, border_color, .. } | Self::Popover { fill, border_color, .. }
            | Self::ConcaveFillet { fill, border_color, .. } => { fill[3] *= factor; border_color[3] *= factor; }
            Self::GlassPanel { tint, border_color, .. } => { tint[3] *= factor; border_color[3] *= factor; }
            Self::ShadowSdf { color, .. } | Self::StrokeQuad { color, .. } | Self::RingArc { color, .. }
            | Self::StepArea { color, .. } | Self::GlyphRun { color, .. } => color[3] *= factor,
            Self::GlassPath { tint, .. } | Self::GlassArc { tint, .. } | Self::Image { tint, .. } | Self::Icon { tint, .. } => tint[3] *= factor,
            Self::FillQuad(quad) => { quad.fill.multiply_alpha(factor); quad.border_color[3] *= factor; }
            Self::TextRun(run) => run.color[3] *= factor,
            Self::Polyline { vertices, .. } => {
                *vertices = vertices.iter().map(|v| PolylineVertex { color: [v.color[0], v.color[1], v.color[2], v.color[3] * factor], ..*v }).collect();
            }
            Self::GlassRail { .. } | Self::Custom(_) => {}
        }
    }

    fn meta(&self) -> (TransformId, Option<ClipId>, EffectId) {
        let (transform, clip, effect) = command_properties!(self, &);
        (*transform, *clip, *effect)
    }

    pub fn properties_mut(&mut self) -> (&mut TransformId, &mut Option<ClipId>, &mut EffectId) {
        command_properties!(self, &mut)
    }

    pub fn remap_transforms(&mut self, mut map: impl FnMut(TransformId) -> TransformId) {
        let transform = self.properties_mut().0;
        *transform = map(*transform);
        if let Self::GlassRail { thumb_transform, .. } = self {
            *thumb_transform = map(*thumb_transform);
        }
    }

    pub fn transform(&self) -> TransformId { self.meta().0 }
    pub fn clip(&self) -> Option<ClipId> { self.meta().1 }
    pub fn effect(&self) -> EffectId { self.meta().2 }

    pub fn world_bounds(&self, transforms: &TransformTree) -> Rect {
        let world = transforms.transform_rect(self.transform(), self.local_bounds());
        match self {
            Self::TextRun(run) => run.rotation.bounds(world),
            Self::Image { rotation, .. } | Self::Icon { rotation, .. } => rotation.bounds(world),
            _ => world,
        }
    }

    pub fn local_bounds(&self) -> Rect {
        match self {
            Self::QuadSdf { rect, .. }
            | Self::StepArea { rect, .. }
            | Self::GlassPanel { rect, .. }
            | Self::GlassPath { rect, .. }
            | Self::ConcaveFillet { rect, .. }
            | Self::Image { rect, .. } => *rect,
            Self::Popover { outline, .. } => outline.bounds(),
            Self::Icon { rect, .. } => *rect,
            Self::FillQuad(fill) => fill.rect,
            Self::Custom(draw) => draw.rect,
            Self::TextRun(run) => run.rect,
            Self::StrokeQuad { rect, width, offset, align, .. } => {
                rect.expand(stroke_expand(*width, *offset, *align).max(0.0))
            }
            Self::RingArc { center, radius, thickness, align, .. }
            | Self::GlassArc { center, radius, thickness, align, .. } => {
                let outer = stroke_expand(*thickness, radius.max(0.0), *align);
                Rect::new(center[0] - outer, center[1] - outer, outer * 2.0, outer * 2.0)
            }
            Self::GlassRail { rect, center_x, travel_y, thumb_half_extents, scale, .. } => {
                let sc = scale.max(0.0);
                let half_w = thumb_half_extents[0].max(0.0) * sc;
                let cap_y = thumb_half_extents[1].max(0.0) * sc;
                let glass = Rect::from_min_max(
                    *center_x - half_w,
                    travel_y[0].min(travel_y[1]) - cap_y,
                    *center_x + half_w,
                    travel_y[0].max(travel_y[1]) + cap_y,
                );
                rect.union(glass).expand(21.0)
            }
            Self::Polyline { vertices, .. } => vertices.iter().fold(Rect::ZERO, |b, v| {
                let r = v.bounds_radius();
                b.union(Rect::new(v.pos[0] - r, v.pos[1] - r, r * 2.0, r * 2.0))
            }),
            Self::ShadowSdf { rect, offset, blur_radius, spread, .. } => {
                rect.shadow_bounds(*offset, *blur_radius, *spread)
            }
            Self::GlyphRun { glyphs, .. } => glyphs.iter().fold(Rect::ZERO, |b, g| {
                b.union(Rect::new(g.x, g.y - g.size_px, g.size_px, g.size_px * 1.4))
            }),
        }
    }

    pub fn paint_world_bounds(&self, transforms: &TransformTree) -> Rect {
        let world = self.world_bounds(transforms);
        let tx = self.transform();
        let (off, sc, eff) = (transforms.world_offset(tx), transforms.world_scale(tx), transforms.effective_scale(tx));
        if sc[0] == sc[1] || eff <= 0.0 {
            return world;
        }
        let rendered = match self {
            Self::StrokeQuad { rect, width, offset, align, .. } if *width > 0.0 => {
                transforms.transform_rect(tx, *rect).expand((stroke_expand(*width, *offset, *align) * eff).max(0.0))
            }
            Self::RingArc { center, radius, thickness, sweep_angle, align, .. }
            | Self::GlassArc { center, radius, thickness, sweep_angle, align, .. }
                if *thickness > 0.0 && sweep_angle.abs() > 1e-6 =>
            {
                let outer = stroke_expand(*thickness * eff, radius.max(0.0) * eff, *align);
                let (cx, cy) = (center[0] * sc[0] + off[0], center[1] * sc[1] + off[1]);
                Rect::new(cx - outer, cy - outer, outer * 2.0, outer * 2.0)
            }
            Self::Polyline { vertices, .. } => vertices.iter().fold(Rect::ZERO, |b, v| {
                let (px, py, r) = (v.pos[0] * sc[0] + off[0], v.pos[1] * sc[1] + off[1], v.bounds_radius() * eff);
                b.union(Rect::new(px - r, py - r, r * 2.0, r * 2.0))
            }),
            Self::ShadowSdf { rect, offset, blur_radius, spread, .. } => transforms
                .transform_rect(tx, *rect)
                .shadow_bounds([offset[0] * sc[0], offset[1] * sc[1]], *blur_radius * eff, *spread * eff),
            _ => return world,
        };
        world.union(rendered)
    }
}

fn stroke_expand(width: f32, base: f32, align: StrokeAlign) -> f32 {
    let w = width.max(0.0);
    match align { StrokeAlign::Inside => base, StrokeAlign::Center => base + w * 0.5, StrokeAlign::Outside => base + w }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RetainedLayer {
    pub id: u64,
    pub revision: u64,
    pub start: usize,
    pub end: usize,
    pub transform: TransformId,
    pub clip: Option<ClipId>,
    pub effect: EffectId,
    pub reserved_elevated: bool,
}

impl RetainedLayer {
    pub fn commands(&self) -> std::ops::Range<usize> { self.start..self.end }
}

pub const DEFAULT_BACKDROP_BLUR_LEVELS: u32 = 3;
pub const DEFAULT_BACKDROP_BLUR_OFFSET: f32 = 3.4;

#[derive(Clone, Debug, PartialEq)]
pub struct DisplayList {
    pub commands: Vec<DrawCmd>,
    pub layers: Vec<RetainedLayer>,
    pub viewport: Size,
    pub scale: f32,
    pub corner_radius: f32,
    pub blur_levels: u32,
    pub blur_offset: f32,
}

impl Default for DisplayList {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            layers: Vec::new(),
            viewport: Size::default(),
            scale: 0.0,
            corner_radius: 0.0,
            blur_levels: DEFAULT_BACKDROP_BLUR_LEVELS,
            blur_offset: DEFAULT_BACKDROP_BLUR_OFFSET,
        }
    }
}

impl DisplayList {
    pub fn new(viewport: Size, scale: f32) -> Self {
        Self {
            commands: Vec::new(),
            layers: Vec::new(),
            viewport,
            scale,
            corner_radius: 0.0,
            blur_levels: DEFAULT_BACKDROP_BLUR_LEVELS,
            blur_offset: DEFAULT_BACKDROP_BLUR_OFFSET,
        }
    }
    pub fn with_corner_radius(mut self, corner_radius: f32) -> Self {
        self.corner_radius = corner_radius.max(0.0);
        self
    }
    pub fn with_backdrop_blur(mut self, levels: u32, offset: f32) -> Self {
        self.blur_levels = levels.clamp(3, 6);
        self.blur_offset = offset.max(0.0);
        self
    }
    pub fn push(&mut self, cmd: DrawCmd) { self.commands.push(cmd); }
    pub fn clear(&mut self) { self.commands.clear(); self.layers.clear(); }
}

pub fn rect_contains_shape(rect: Rect, shape: ShapeKind, radii: Radii, point: [f32; 2], curve: CornerCurve) -> bool {
    if !rect.contains(point) {
        return false;
    }
    match shape {
        ShapeKind::Circle if radii == Radii::ZERO => {
            let rx = rect.width * 0.5;
            let ry = rect.height * 0.5;
            let dx = (point[0] - (rect.x + rx)) / rx;
            let dy = (point[1] - (rect.y + ry)) / ry;
            CornerCurve::CIRCLE.contains_unit(dx, dy)
        }
        ShapeKind::Superellipse => {
            let rx = rect.width * 0.5;
            let ry = rect.height * 0.5;
            if rx <= 0.0 || ry <= 0.0 {
                return false;
            }
            let dx = (point[0] - (rect.x + rx)) / rx;
            let dy = (point[1] - (rect.y + ry)) / ry;
            curve.contains_unit(dx, dy)
        }
        ShapeKind::Circle | ShapeKind::Squircle => {
            let corner = if shape == ShapeKind::Circle { CornerCurve::CIRCLE } else { curve };
            let [tl, tr, br, bl] = radii.clamped_signed(rect.width, rect.height).0;
            if tl == 0.0 && tr == 0.0 && br == 0.0 && bl == 0.0 {
                return true;
            }
            let max_x = rect.max_x();
            let max_y = rect.max_y();
            if tl > 0.0 && point[0] < rect.x + tl && point[1] < rect.y + tl {
                return corner.norm(point[0] - (rect.x + tl), point[1] - (rect.y + tl)) <= tl;
            }
            if tl < 0.0 && corner.norm(point[0] - rect.x, point[1] - rect.y) < -tl {
                return false;
            }
            if tr > 0.0 && point[0] > max_x - tr && point[1] < rect.y + tr {
                return corner.norm(point[0] - (max_x - tr), point[1] - (rect.y + tr)) <= tr;
            }
            if tr < 0.0 && corner.norm(max_x - point[0], point[1] - rect.y) < -tr {
                return false;
            }
            if br > 0.0 && point[0] > max_x - br && point[1] > max_y - br {
                return corner.norm(point[0] - (max_x - br), point[1] - (max_y - br)) <= br;
            }
            if br < 0.0 && corner.norm(max_x - point[0], max_y - point[1]) < -br {
                return false;
            }
            if bl > 0.0 && point[0] < rect.x + bl && point[1] > max_y - bl {
                return corner.norm(point[0] - (rect.x + bl), point[1] - (max_y - bl)) <= bl;
            }
            if bl < 0.0 && corner.norm(point[0] - rect.x, max_y - point[1]) < -bl {
                return false;
            }
            true
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitArc {
    pub radius: f32,
    pub start: f32,
    pub sweep: f32,
    pub thickness: f32,
}

impl HitArc {
    fn contains(self, rect: Rect, point: [f32; 2]) -> bool {
        let p = [point[0] - rect.x - rect.width * 0.5, point[1] - rect.y - rect.height * 0.5];
        let direction = self.sweep.signum();
        let span = self.sweep.abs();
        let offset = (direction * (p[1].atan2(p[0]) - self.start)).rem_euclid(std::f32::consts::TAU);
        let along = if offset <= span { offset } else if offset - span < std::f32::consts::TAU - offset { span } else { 0.0 };
        let (sin, cos) = (self.start + direction * along).sin_cos();
        (p[0] - self.radius * cos).hypot(p[1] - self.radius * sin) <= self.thickness * 0.5
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum HitMask {
    Arc(HitArc),
    OutsideCircle { center: [f32; 2], radius: f32 },
    OutsideCorner { center: [f32; 2], radius: f32 },
    Path { origin: [f32; 2], scale: f32, path: Arc<PathMask> },
}

impl HitMask {
    pub fn scale(self, factor: f32) -> Self {
        match self {
            Self::Arc(arc) => Self::Arc(HitArc {
                radius: arc.radius * factor,
                thickness: arc.thickness * factor,
                ..arc
            }),
            Self::OutsideCircle { center, radius } => Self::OutsideCircle {
                center: [center[0] * factor, center[1] * factor],
                radius: radius * factor,
            },
            Self::OutsideCorner { center, radius } => Self::OutsideCorner {
                center: [center[0] * factor, center[1] * factor],
                radius: radius * factor,
            },
            Self::Path { origin, scale, path } => Self::Path {
                origin: [origin[0] * factor, origin[1] * factor],
                scale: scale * factor,
                path,
            },
        }
    }

    fn contains(&self, rect: Rect, point: [f32; 2], curve: CornerCurve) -> bool {
        rect.contains(point) && self.contains_expanded(rect, point, 0.0, curve)
    }

    pub fn contains_expanded(&self, rect: Rect, point: [f32; 2], slop: f32, curve: CornerCurve) -> bool {
        let slop = slop.max(0.0);
        match self {
            Self::Arc(arc) => HitArc { thickness: arc.thickness + slop * 2.0, ..*arc }.contains(rect, point),
            Self::OutsideCircle { center, radius } => {
                (point[0] - rect.x - center[0]).hypot(point[1] - rect.y - center[1]) >= (radius - slop).max(0.0)
            }
            Self::OutsideCorner { center, radius } => {
                curve.norm(point[0] - rect.x - center[0], point[1] - rect.y - center[1]) >= (radius - slop).max(0.0)
            }
            Self::Path { origin, scale, path } => *scale > 0.0 && path.contains([
                (point[0] - rect.x - origin[0]) / *scale,
                (point[1] - rect.y - origin[1]) / *scale,
            ]),
        }
    }
}

pub use contact_gestures::TapDevice as HitPointerKind;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HitPointerFilter {
    #[default]
    All,
    TouchOnly,
    NonTouch,
    MouseOnly,
    NonPen,
}

impl HitPointerFilter {
    pub const fn matches_kind(self, kind: HitPointerKind) -> bool {
        match self {
            Self::All => true,
            Self::TouchOnly => matches!(kind, HitPointerKind::Touch),
            Self::NonTouch => !matches!(kind, HitPointerKind::Touch),
            Self::MouseOnly => matches!(kind, HitPointerKind::Mouse),
            Self::NonPen => !matches!(kind, HitPointerKind::Pen),
        }
    }

    pub const fn matches_touch(self, is_touch: bool) -> bool {
        self.matches_kind(if is_touch { HitPointerKind::Touch } else { HitPointerKind::Mouse })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HitPriority {
    #[default]
    Control,
    SurfaceBody,
    Connector,
    Blocker,
}

#[derive(Clone, Copy, Debug)]
pub struct HitWinner<T> {
    connector: Option<T>,
    blocked: Option<T>,
}

impl<T> Default for HitWinner<T> {
    fn default() -> Self { Self { connector: None, blocked: None } }
}

impl<T> HitWinner<T> {
    pub fn visit<R>(&mut self, priority: HitPriority, item: T, mut accept: impl FnMut(T) -> Option<R>) -> Option<R> {
        match priority {
            HitPriority::Blocker => {
                self.blocked.get_or_insert(item);
                None
            }
            HitPriority::Connector => {
                self.connector.get_or_insert(item);
                None
            }
            HitPriority::SurfaceBody => {
                if let Some(c) = self.connector.take() && let Some(res) = accept(c) {
                    return Some(res);
                }
                accept(item)
            }
            HitPriority::Control => accept(item),
        }
    }

    pub fn has_blocker(&self) -> bool { self.blocked.is_some() }

    pub fn finish<R>(self, mut accept: impl FnMut(T) -> Option<R>) -> (Option<T>, Option<R>) {
        let hit = self.connector.and_then(&mut accept);
        (self.blocked, hit)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitRegion {
    pub id: NodeId,
    pub mask: Option<HitMask>,
    pub rect: Rect,
    pub shape: ShapeKind,
    pub radii: Radii,
    pub opaque: bool,
    pub priority: HitPriority,
    pub scroll_id: Option<ScrollId>,
    pub window_part: Option<WindowPart>,
    pub pointer_filter: HitPointerFilter,
    pub exclusive_touch: bool,
    pub allow_finger: bool,
    pub live_adjustment: bool,
    pub surface: Option<SurfaceId>,
    pub steer: Option<SteerKey>,
    pub menu_trigger: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowPart {
    Caption,
    Maximize,
}

impl HitRegion {
    pub fn contains(&self, point: [f32; 2], curve: CornerCurve) -> bool {
        self.contains_at(self.rect, point, curve)
    }

    pub fn contains_at(&self, rect: Rect, point: [f32; 2], curve: CornerCurve) -> bool {
        self.mask.as_ref().map_or_else(
            || rect_contains_shape(rect, self.shape, self.radii, point, curve),
            |mask| mask.contains(rect, point, curve),
        )
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitRegionBuilder {
    regions: Vec<HitRegion>,
    curve: CornerCurve,
}

impl HitRegionBuilder {
    pub fn new(curve: CornerCurve) -> Self { Self { regions: Vec::new(), curve } }
    pub fn corner_curve(&self) -> CornerCurve { self.curve }
    pub fn clear(&mut self) { self.regions.clear(); }
    pub fn truncate(&mut self, len: usize) { self.regions.truncate(len); }
    pub fn rect_at(&self, index: usize) -> Option<Rect> { self.regions.get(index).map(|region| region.rect) }
    pub fn set_rect_at(&mut self, index: usize, rect: Rect) { if let Some(region) = self.regions.get_mut(index) { region.rect = rect; } }
    pub fn push(&mut self, rect: Rect, opaque: bool, scroll_id: Option<ScrollId>) -> NodeId {
        self.push_shaped(rect, ShapeKind::Squircle, Radii::ZERO, opaque, scroll_id)
    }
    pub fn push_shaped(
        &mut self,
        rect: Rect,
        shape: ShapeKind,
        radii: Radii,
        opaque: bool,
        scroll_id: Option<ScrollId>,
    ) -> NodeId {
        let id = NodeId::from_raw((self.regions.len() + 1) as u32);
        self.regions.push(HitRegion {
            id,
            rect,
            shape,
            radii,
            opaque,
            priority: HitPriority::Control,
            scroll_id,
            mask: None,
            window_part: None,
            pointer_filter: HitPointerFilter::All,
            exclusive_touch: false,
            allow_finger: false,
            live_adjustment: false,
            surface: None,
            steer: None,
            menu_trigger: false,
        });
        id
    }
    pub fn set_allow_finger(&mut self, id: NodeId, allow: bool) {
        if let Some(index) = self.index_of(id) {
            self.regions[index].allow_finger = allow;
        }
    }
    pub fn set_mask(&mut self, id: NodeId, mask: HitMask) {
        if let Some(index) = self.index_of(id) {
            self.regions[index].mask = Some(mask);
        }
    }
    pub fn set_pointer_filter(&mut self, id: NodeId, filter: HitPointerFilter) {
        if let Some(index) = self.index_of(id) {
            self.regions[index].pointer_filter = filter;
        }
    }
    pub fn set_exclusive_touch(&mut self, id: NodeId) {
        if let Some(index) = self.index_of(id) {
            self.regions[index].exclusive_touch = true;
        }
    }
    pub fn set_surface(&mut self, id: NodeId, surface: Option<SurfaceId>) { if let Some(i) = self.index_of(id) { self.regions[i].surface = surface; } }
    pub fn set_steer(&mut self, id: NodeId, steer: Option<SteerKey>) { if let Some(i) = self.index_of(id) { self.regions[i].steer = steer; } }
    pub fn set_menu_trigger(&mut self, id: NodeId, is_trigger: bool) { if let Some(i) = self.index_of(id) { self.regions[i].menu_trigger = is_trigger; } }
    pub fn mark_exclusive_touch_from(&mut self, start: usize) {
        for region in self.regions.get_mut(start..).into_iter().flatten() {
            region.exclusive_touch = true;
        }
    }
    pub fn set_window_part(&mut self, id: NodeId, part: WindowPart) {
        if let Some(index) = self.index_of(id) {
            self.regions[index].window_part = Some(part);
        }
    }
    pub fn mark_last_window_part(&mut self, rect: Rect, part: WindowPart) {
        if let Some(last) = self.regions.last_mut().filter(|last| last.rect == rect) {
            last.window_part = Some(part);
        }
    }

    pub fn transform_range(&mut self, range: std::ops::Range<usize>, translation: [f32; 2], scale: f32) {
        let Some(slice) = self.regions.get_mut(range) else { return };
        for r in slice {
            r.rect = r.rect.scale(scale).translate(translation[0], translation[1]);
            r.radii = r.radii.scale(scale);
            r.mask = r.mask.take().map(|m| m.scale(scale));
        }
    }

    pub fn index_of(&self, id: NodeId) -> Option<usize> {
        let idx = id.raw().checked_sub(1)? as usize;
        (idx < self.regions.len()).then_some(idx)
    }
    pub fn iter(&self) -> std::slice::Iter<'_, HitRegion> { self.regions.iter() }
    pub fn drain(&mut self) -> Vec<HitRegion> { std::mem::take(&mut self.regions) }
    pub fn build(self) -> HitTestRegions { HitTestRegions::from_vec(self.regions).with_corner_curve(self.curve) }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupPointer { pub base: [f32; 2], pub tip: [f32; 2], pub half_width: f32 }

impl PopupPointer {
    pub fn bounds(self) -> Rect {
        let [x, y] = self.base;
        let [tx, ty] = self.tip;
        let w = self.half_width;
        if x == tx { Rect::new(x-w, y.min(ty), 2.*w, (y-ty).abs()) }
        else { Rect::new(x.min(tx), y-w, (x-tx).abs(), 2.*w) }
    }

    pub fn triangle(self) -> Option<[f32; 6]> {
        let ([bx, by], [tx, ty], w) = (self.base, self.tip, self.half_width);
        let (dx, dy) = (tx - bx, ty - by);
        let len = dx.hypot(dy);
        if len <= 1e-4 || w <= 0. { return None; }
        let (px, py) = (-dy / len * w, dx / len * w);
        Some([bx + px, by + py, bx - px, by - py, tx, ty])
    }

    fn reach_at(self, y: f32) -> f32 {
        let bounds = self.bounds();
        let [rx, ry] = if self.base[0] == self.tip[0] { [self.half_width, bounds.height] }
            else { [bounds.width, self.half_width] };
        rx * (1. - (y-self.base[1]).abs()/ry)
    }

    pub fn input_rects(self, mut add: impl FnMut(Rect)) {
        let clip = self.bounds();
        for y in clip.y.floor() as i32..clip.max_y().ceil() as i32 {
            let center = y as f32 + 0.5;
            if center < clip.y || center >= clip.max_y() { continue; }
            let reach = self.reach_at(center);
            let left = ((self.base[0] - reach).max(clip.x) - 0.5).ceil();
            let right = ((self.base[0] + reach).min(clip.max_x()) - 0.5).ceil();
            if right > left { add(Rect::new(left, y as f32, right - left, 1.)); }
        }
    }

    fn contains(self, [x, y]: [f32; 2]) -> bool {
        self.bounds().contains([x, y]) && (x-self.base[0]).abs() <= self.reach_at(y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BackgroundClip { #[default] BorderBox, PaddingBox }

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupOutline {
    pub rect: Rect, pub radius: f32, pub shape: ShapeKind, pub pointer: Option<PopupPointer>,
}

impl PopupOutline {
    pub fn bounds(self) -> Rect { self.pointer.map_or(self.rect, |p| self.rect.union(p.bounds())) }
    pub const fn radii(self) -> Radii { Radii::uniform(self.radius) }

    pub const fn rectangular(rect: Rect) -> Self {
        Self { rect, radius: 0., shape: ShapeKind::Squircle, pointer: None }
    }

    pub fn translated(self, x: f32, y: f32) -> Self {
        Self { rect: self.rect.translate(x, y), pointer: self.pointer.map(|p| PopupPointer {
            base: [p.base[0]+x, p.base[1]+y], tip: [p.tip[0]+x, p.tip[1]+y], ..p
        }), ..self }
    }

    pub fn transformed(self, translation: [f32; 2], scale: f32) -> Self {
        let map = |[x, y]: [f32; 2]| [x * scale + translation[0], y * scale + translation[1]];
        let [x, y] = map([self.rect.x, self.rect.y]);
        Self {
            rect: Rect::new(x, y, self.rect.width * scale, self.rect.height * scale),
            radius: self.radius * scale,
            pointer: self.pointer.map(|p| PopupPointer {
                base: map(p.base),
                tip: map(p.tip),
                half_width: p.half_width * scale,
            }),
            ..self
        }
    }

    fn curve_band(&self) -> f32 {
        match self.shape {
            ShapeKind::Circle | ShapeKind::Squircle => self.radius,
            ShapeKind::Superellipse => self.rect.height * 0.5,
        }
    }

    fn inset_at(&self, y: f32, curve: CornerCurve) -> f32 {
        let band = self.curve_band();
        let dy = band - (y - self.rect.y).min(self.rect.max_y() - y);
        if dy <= 0. || band <= 0. { return 0.; }
        let t = (dy / band).clamp(0., 1.);
        match self.shape {
            ShapeKind::Circle => band * CornerCurve::CIRCLE.inset_at(t),
            ShapeKind::Squircle => band * curve.inset_at(t),
            ShapeKind::Superellipse => (self.rect.width * 0.5).max(0.) * curve.inset_at(t),
        }
    }

    pub fn contains(&self, point: [f32; 2], curve: CornerCurve) -> bool {
        let dx = self.inset_at(point[1], curve);
        (self.rect.contains(point) && point[0] >= self.rect.x + dx && point[0] < self.rect.max_x() - dx)
            || self.pointer.is_some_and(|p| p.contains(point))
    }

    pub fn input_rects(self, curve: CornerCurve, mut add: impl FnMut(Rect)) {
        let edge = |n: f32| (n - 0.5).ceil() as i32;
        let band = self.curve_band();
        let middle_top = edge(self.rect.y + band);
        let middle_bottom = edge(self.rect.max_y() - band);
        if middle_bottom > middle_top {
            add(Rect::new(self.rect.x, middle_top as f32, self.rect.width, (middle_bottom-middle_top) as f32));
        }
        for y in (edge(self.rect.y)..middle_top).chain(middle_bottom..edge(self.rect.max_y())) {
            let dx = self.inset_at(y as f32 + 0.5, curve);
            let left = edge(self.rect.x + dx);
            let right = edge(self.rect.max_x() - dx);
            if right > left { add(Rect::new(left as f32, y as f32, (right-left) as f32, 1.)); }
        }
        if let Some(p) = self.pointer { p.input_rects(add); }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresentedMenuPane {
    pub id: u64,
    pub rows_id: u64,
    pub outline: PopupOutline,
    pub rows: Arc<[(usize, Rect)]>,
}

impl PresentedMenuPane {
    pub fn hit_row(&self, point: [f32; 2]) -> Option<usize> {
        self.rows.iter().find_map(|&(index, rect)| rect.contains(point).then_some(index))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresentedMenu {
    pub generation: u64,
    pub panes: Arc<[PresentedMenuPane]>,
}

impl PresentedMenu {
    pub fn hit_pane(&self, point: [f32; 2], curve: CornerCurve) -> Option<&PresentedMenuPane> {
        self.panes.iter().rev().find(|pane| pane.outline.contains(point, curve))
    }

    pub fn contains(&self, point: [f32; 2], curve: CornerCurve) -> bool {
        self.hit_pane(point, curve).is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransformClipBand {
    pub start: usize,
    pub end: usize,
    pub transform: TransformId,
    pub clip: Option<ClipShape>,
    pub scale: [f32; 2],
    pub point_only: bool,
}

impl TransformClipBand {
    pub const fn new(start: usize, end: usize, transform: TransformId, clip: Rect) -> Self {
        Self { start, end, transform, clip: Some(ClipShape::rect(clip)), scale: [1.0, 1.0], point_only: false }
    }

    pub const fn contains(self, index: usize) -> bool {
        index >= self.start && index < self.end
    }

    pub fn apply(self, rect: Rect, offset: [f32; 2]) -> Rect {
        if self.point_only { return rect; }
        self.apply_visible(rect, offset)
    }

    pub fn apply_visible(self, rect: Rect, offset: [f32; 2]) -> Rect {
        let [sx, sy] = self.scale;
        let transformed = Rect::new(rect.x * sx + offset[0], rect.y * sy + offset[1], rect.width * sx, rect.height * sy);
        match self.clip {
            Some(clip) => transformed.intersect(clip.rect),
            None => transformed,
        }
    }
}

pub fn apply_transform_bands(
    mut rect: Rect,
    index: usize,
    bands: &[TransformClipBand],
    mut offset_of: impl FnMut(TransformId) -> [f32; 2],
) -> Rect {
    for band in bands {
        if band.contains(index) {
            rect = band.apply(rect, offset_of(band.transform));
        }
    }
    rect
}

pub fn unapply_transform_bands<B>(
    mut point: [f32; 2],
    index: usize,
    bands: &[B],
    curve: CornerCurve,
    band_of: impl Fn(&B) -> TransformClipBand,
    mut offset_of: impl FnMut(&B) -> [f32; 2],
) -> Option<[f32; 2]> {
    for entry in bands.iter().rev() {
        let band = band_of(entry);
        if !band.contains(index) { continue; }
        if let Some(clip) = band.clip && !clip.contains(point, curve) {
            return None;
        }
        let off = offset_of(entry);
        let [sx, sy] = band.scale;
        if sx.abs() < f32::EPSILON || sy.abs() < f32::EPSILON {
            return None;
        }
        point = [(point[0] - off[0]) / sx, (point[1] - off[1]) / sy];
    }
    Some(point)
}

#[derive(Clone, Debug, PartialEq)]
pub struct PresentedEdgeCandidate {
    pub revision: u64,
    pub sheet_rect: Rect,
    pub axis: u8,
    pub closing_sign: f32,
    pub reach: f32,
    pub closing_only: bool,
    pub grip_binding: u64,
    pub touch_slop: f32,
    pub hold_ns: u64,
    pub exclusions: Option<display_geometry::SharedHitTest>,
}

impl PresentedEdgeCandidate {
    pub fn strip_contains(&self, point: [f32; 2]) -> bool {
        if self.sheet_rect.contains(point) { return false; }
        let along = usize::from(self.axis != 0);
        let [start, extent, cross, length] = if along == 0 {
            [self.sheet_rect.x, self.sheet_rect.width, self.sheet_rect.y, self.sheet_rect.height]
        } else {
            [self.sheet_rect.y, self.sheet_rect.height, self.sheet_rect.x, self.sheet_rect.width]
        };
        if !(cross..=cross + length).contains(&point[1 - along]) { return false; }
        let distance = if self.closing_sign > 0.0 { start - point[along] } else { point[along] - (start + extent) };
        (0.0..=self.reach).contains(&distance)
    }

    pub fn excluded(&self, point: [f32; 2]) -> bool {
        self.exclusions.as_ref().is_some_and(|e| e.contains(point))
    }

    pub fn contains(&self, point: [f32; 2]) -> bool {
        self.strip_contains(point) && !self.excluded(point)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HitTestRegions(
    pub Arc<[HitRegion]>,
    pub Arc<[SurfaceEntry]>,
    pub (Option<Box<CanvasSurfacePlan>>, f32),
    pub Arc<[Rect]>,
    pub Option<PresentedMenu>,
    pub CornerCurve,
    pub Arc<[(ScrollId, Rect, [f32; 2])]>,
    pub bool,
    pub Option<Box<PresentedEdgeCandidate>>,
    pub Arc<[(TransformClipBand, [f32; 2])]>,
);

impl Default for HitTestRegions {
    fn default() -> Self { Self::from_vec(Vec::new()) }
}

impl HitTestRegions {
    pub fn from_vec(regions: Vec<HitRegion>) -> Self {
        let regions = if regions.is_empty() { Arc::default() } else { Arc::from(regions) };
        Self(regions, Arc::default(), (None, 0.0), Arc::default(), None, CornerCurve::SQUIRCLE, Arc::default(), false, None, Arc::default())
    }
    pub fn with_surfaces(mut self, surfaces: Arc<[SurfaceEntry]>, touch_slop: f32) -> Self {
        self.2 = (CanvasSurfacePlan::from_entries(&surfaces, &[]).map(Box::new), touch_slop);
        self.1 = surfaces;
        self
    }
    pub fn with_corner_curve(mut self, curve: CornerCurve) -> Self { self.5 = curve; self }
    pub fn with_scroll_viewports(mut self, viewports: Vec<(ScrollId, Rect, [f32; 2])>) -> Self { self.6 = Arc::from(viewports); self }
    pub fn with_preferences_open(mut self, open: bool) -> Self { self.7 = open; self }
    pub fn with_edge_candidate(mut self, candidate: Option<PresentedEdgeCandidate>) -> Self { self.8 = candidate.map(Box::new); self }
    pub fn with_transform_bands(mut self, bands: Vec<(TransformClipBand, [f32; 2])>) -> Self { self.9 = Arc::from(bands); self }
    pub fn surfaces(&self) -> &[SurfaceEntry] { &self.1 }
    pub fn canvas_plan(&self) -> Option<&CanvasSurfacePlan> { self.2.0.as_deref() }
    pub fn touch_slop(&self) -> f32 { self.2.1 }
    pub fn popover(&self) -> Option<SurfaceEntry> { self.1.iter().copied().rev().find(|s| s.id.owner == SurfaceOwner::Popover) }
    pub fn visible_part(&self, index: usize) -> Rect { self.visible_part_sampled(index, &[], &[]) }
    pub fn visible_part_sampled(&self, index: usize, scrolls: &[(ScrollId, Rect, [f32; 2])], transforms: &[(TransformId, [f32; 2])]) -> Rect {
        let Some(r) = self.0.get(index) else { return Rect::ZERO };
        if r.rect.is_empty() { return Rect::ZERO; }
        let mut rect = match r.scroll_id {
            Some(sid) => match scrolls.iter().rev().find(|(id, _, _)| *id == sid) {
                Some((_, vp, delta)) => r.rect.translate(delta[0], delta[1]).intersect(*vp),
                None => self.6.iter().rev().find(|(id, _, _)| *id == sid).map_or(r.rect, |(_, vp, _)| r.rect.intersect(*vp)),
            },
            None => r.rect,
        };
        for &(band, def) in self.9.iter() {
            if rect.is_empty() { return Rect::ZERO; }
            if !band.contains(index) { continue; }
            let off = transforms.iter().rev().find_map(|&(id, v)| (id == band.transform).then_some(v)).unwrap_or(def);
            rect = band.apply_visible(rect, off);
        }
        rect
    }
    pub fn live_adjustment_bounds(&self, viewport: Size, scrolls: &[(ScrollId, Rect, [f32; 2])], transforms: &[(TransformId, [f32; 2])]) -> Vec<Rect> {
        let vp = Rect::new(0.0, 0.0, viewport.width, viewport.height);
        if vp.is_empty() { return Vec::new(); }
        self.0.iter().enumerate().filter_map(|(i, r)| {
            (r.live_adjustment && r.opaque && !r.exclusive_touch && r.pointer_filter.matches_touch(true) && !r.rect.is_empty())
                .then(|| self.visible_part_sampled(i, scrolls, transforms).intersect(vp))
                .filter(|rect| !rect.is_empty())
        }).collect()
    }
    pub fn surface_bounds(&self, id: SurfaceId) -> Option<Rect> {
        let mut union = Rect::ZERO;
        for (i, r) in self.0.iter().enumerate() {
            if r.surface != Some(id) || r.rect.is_empty() { continue; }
            let rect = self.visible_part(i);
            if !rect.is_empty() { union = if union.is_empty() { rect } else { union.union(rect) }; }
        }
        (!union.is_empty()).then_some(union)
    }
    pub fn has_active_popup(&self, ignored_popups: &[SurfaceId]) -> bool {
        self.1.iter().any(|s| s.preset.is_popup() && !ignored_popups.contains(&s.id))
    }
    pub fn has_blocking_popup(&self, ignored_popups: &[SurfaceId]) -> bool {
        self.1.iter().any(|s| s.preset.is_popup() && s.preset.blocks_canvas(HitPointerKind::Mouse) && !ignored_popups.contains(&s.id))
    }
    pub fn decide_popups(&self, press: SurfacePress, ignored_popups: &[SurfaceId]) -> contact_gestures::PopupDecision {
        contact_gestures::decide_popups(&self.1, press, ignored_popups)
    }
    pub fn corner_curve(&self) -> CornerCurve { self.5 }
    pub fn scroll_viewports(&self) -> &[(ScrollId, Rect, [f32; 2])] { &self.6 }
    pub fn preferences_open(&self) -> bool { self.7 }
    pub fn edge_candidate(&self) -> Option<&PresentedEdgeCandidate> { self.8.as_deref() }
    pub fn pen_surface_at(&self, point: [f32; 2]) -> bool { self.3.iter().any(|r| r.contains(point)) }
    pub fn menu(&self) -> Option<&PresentedMenu> { self.4.as_ref() }
    pub fn sample_transforms(&self, transforms: &TransformTree) -> Arc<[(TransformId, [f32; 2])]> {
        if self.9.is_empty() {
            return Arc::default();
        }
        let mut out: Vec<(TransformId, [f32; 2])> = Vec::with_capacity(self.9.len());
        for (band, default_off) in self.9.iter() {
            if band.transform == TransformId::ROOT || out.iter().any(|(id, _)| *id == band.transform) {
                continue;
            }
            let off = transforms.get(band.transform).map_or(*default_off, |node| node.translation);
            out.push((band.transform, off));
        }
        Arc::from(out)
    }
    fn region_contains(
        &self,
        index: usize,
        r: &HitRegion,
        point: [f32; 2],
        scrolls: &[(ScrollId, Rect, [f32; 2])],
        transforms: &[(TransformId, [f32; 2])],
    ) -> bool {
        let Some(local) = unapply_transform_bands(point, index, &self.9, self.5, |&(b, _)| b, |&(b, def)| {
            transforms.iter().rev().find_map(|&(id, v)| (id == b.transform).then_some(v)).unwrap_or(def)
        }) else { return false; };
        if let Some(sid) = r.scroll_id {
            if let Some((_, vp, delta)) = scrolls.iter().rev().find(|(id, _, _)| *id == sid) {
                return vp.contains(local) && r.contains_at(r.rect.translate(delta[0], delta[1]), local, self.5);
            }
            if let Some((_, vp, _)) = self.6.iter().rev().find(|(id, _, _)| *id == sid) {
                return vp.contains(local) && r.contains(local, self.5);
            }
        }
        r.contains(local, self.5)
    }
    pub fn hit_test(&self, point: [f32; 2]) -> Option<&HitRegion> {
        self.0.iter().enumerate().rev().find_map(|(i, r)| self.region_contains(i, r, point, &[], &[]).then_some(r))
    }
    pub fn hit_test_for(&self, point: [f32; 2], is_touch: bool) -> Option<&HitRegion> {
        self.0.iter().enumerate().rev().find_map(|(i, r)| {
            (r.pointer_filter.matches_touch(is_touch) && self.region_contains(i, r, point, &[], &[])).then_some(r)
        })
    }
    pub fn opaque_hit_sampled_for(&self, point: [f32; 2], kind: HitPointerKind, scrolls: &[(ScrollId, Rect, [f32; 2])], transforms: &[(TransformId, [f32; 2])]) -> Option<&HitRegion> {
        let mut winner = HitWinner::default();
        for (i, r) in self.0.iter().enumerate().rev() {
            if !r.opaque || !r.pointer_filter.matches_kind(kind) || !self.region_contains(i, r, point, scrolls, transforms) {
                continue;
            }
            if let Some(hit) = winner.visit(r.priority, r, Some) {
                return Some(hit);
            }
        }
        let (blocked, hit) = winner.finish(Some);
        hit.or(blocked)
    }
    pub fn opaque_hit_sampled(&self, point: [f32; 2], is_touch: bool, scrolls: &[(ScrollId, Rect, [f32; 2])], transforms: &[(TransformId, [f32; 2])]) -> Option<&HitRegion> {
        self.opaque_hit_sampled_for(point, if is_touch { HitPointerKind::Touch } else { HitPointerKind::Mouse }, scrolls, transforms)
    }
    pub fn opaque_hit_for(&self, point: [f32; 2], kind: HitPointerKind) -> Option<&HitRegion> {
        self.opaque_hit_sampled_for(point, kind, &[], &[])
    }
    pub fn opaque_hit_scrolled(&self, point: [f32; 2], is_touch: bool, scrolls: &[(ScrollId, Rect, [f32; 2])]) -> Option<&HitRegion> {
        self.opaque_hit_sampled(point, is_touch, scrolls, &[])
    }
    pub fn opaque_at(&self, point: [f32; 2]) -> bool {
        self.opaque_hit_scrolled(point, false, &[]).is_some()
    }
    pub fn opaque_at_for(&self, point: [f32; 2], is_touch: bool) -> bool {
        self.opaque_hit_scrolled(point, is_touch, &[]).is_some()
    }
    pub fn exclusive_touch_at(&self, point: [f32; 2]) -> bool {
        self.opaque_hit_scrolled(point, true, &[]).is_some_and(|r| r.exclusive_touch)
    }
    pub fn window_part_at(&self, point: [f32; 2]) -> Option<WindowPart> {
        self.0.iter().enumerate().rev()
            .find_map(|(i, r)| (r.opaque && self.region_contains(i, r, point, &[], &[])).then_some(r))
            .and_then(|r| r.window_part)
    }
    pub fn caption_band(&self) -> Option<f32> {
        self.0.iter()
            .filter(|region| region.window_part == Some(WindowPart::Caption) && region.rect.y <= 0.5)
            .map(|region| region.rect.y + region.rect.height)
            .reduce(f32::max)
    }
}

#[derive(Debug)]
pub struct GlassStill {
    pub scene: SceneTransaction,
    pub paper: Rect,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SceneTransaction {
    pub display_list: Arc<DisplayList>,
    pub transforms: TransformTree,
    pub clips: ClipTree,
    pub effects: EffectTree,
    pub scrolls: ScrollTree,
    pub hit_regions: HitTestRegions,
    pub dirty_rects: Vec<Rect>,
    pub full_redraw: bool,
}

impl SceneTransaction {
    pub fn text_runs_in_view(&self) -> impl Iterator<Item = (&TextRun, Rect)> {
        let size = self.display_list.viewport;
        let viewport = Rect::new(0., 0., size.width, size.height);
        self.display_list.commands.iter().filter_map(move |cmd| {
            let DrawCmd::TextRun(run) = cmd else { return None };
            if run.text.is_empty() || run.color[3] * self.effects.effective_opacity(run.effect) <= 0. { return None; }
            let rect = cmd.world_bounds(&self.transforms);
            let clip = run.clip.and_then(|id| self.clips.resolved(id, &self.transforms));
            let visible = clip.map_or(viewport, |(clip, _)| clip.intersect(viewport));
            (!rect.intersect(visible).is_empty()).then_some((run, rect))
        })
    }

    pub fn empty(viewport: Size, scale: f32) -> Self {
        Self {
            display_list: Arc::new(DisplayList::new(viewport, scale)),
            transforms: TransformTree::new(),
            clips: ClipTree::new(),
            effects: EffectTree::new(),
            scrolls: ScrollTree::new(),
            hit_regions: HitTestRegions::default(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        }
    }

    pub fn copy_from(&mut self, src: &Self) {
        self.display_list = src.display_list.clone();
        self.transforms.copy_from(&src.transforms);
        self.clips.copy_from(&src.clips);
        self.effects.copy_from(&src.effects);
        self.scrolls.copy_from(&src.scrolls);
        self.hit_regions = src.hit_regions.clone();
        self.dirty_rects.clear();
        self.dirty_rects.extend_from_slice(&src.dirty_rects);
        self.full_redraw = src.full_redraw;
    }
}
