use std::collections::HashMap;

use crate::display::f32_key;

pub fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const fn new(width: f32, height: f32) -> Self { Self { width, height } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FontFamilyKind {
    #[default]
    SansSerif,
    Monospace,
    Serif,
    Named(&'static str),
}

impl FontFamilyKind {
    pub fn with_fallbacks<T>(self, generic: T, emoji: T, named: impl FnOnce(&'static str) -> T, apply: impl FnOnce(&[T])) {
        match self {
            Self::Named(name) => apply(&[named(name), generic, emoji]),
            _ => apply(&[generic, emoji]),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::SansSerif => "sans-serif",
            Self::Monospace => "monospace",
            Self::Serif => "serif",
            Self::Named(name) => name,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextWrap {
    #[default]
    Word,
    WordChar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub font_size: f32,
    pub font_weight: f32,
    pub family: FontFamilyKind,
    pub wrap: TextWrap,
    pub tabular_nums: bool,
    pub line_height: Option<f32>,
}

impl Default for TextStyle {
    fn default() -> Self { Self::new(14.0) }
}

impl TextStyle {
    pub const fn new(font_size: f32) -> Self {
        Self { font_size, font_weight: 400.0, family: FontFamilyKind::SansSerif, wrap: TextWrap::Word, tabular_nums: false, line_height: None }
    }
    pub const fn with_weight(mut self, font_weight: f32) -> Self { self.font_weight = font_weight; self }
    pub const fn with_family(mut self, family: FontFamilyKind) -> Self { self.family = family; self }
    pub const fn with_wrap(mut self, wrap: TextWrap) -> Self { self.wrap = wrap; self }
    pub const fn with_tabular_nums(mut self, tabular_nums: bool) -> Self { self.tabular_nums = tabular_nums; self }
    pub const fn with_line_height(mut self, line_height: Option<f32>) -> Self { self.line_height = line_height; self }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMeasureRequest<'a> {
    pub text: &'a str,
    pub style: TextStyle,
    pub max_width: Option<f32>,
    pub max_lines: Option<u32>,
}

impl<'a> TextMeasureRequest<'a> {
    pub const fn new(text: &'a str, style: TextStyle) -> Self {
        Self { text, style, max_width: None, max_lines: None }
    }
    pub const fn with_max_width(mut self, max_width: Option<f32>) -> Self { self.max_width = max_width; self }
    pub const fn with_max_lines(mut self, max_lines: Option<u32>) -> Self { self.max_lines = max_lines; self }
}

pub trait TextMeasurer {
    fn measure(&mut self, text: &str, font_size: f32, font_weight: f32, max_width: Option<f32>) -> Size;

    fn measure_styled(&mut self, req: TextMeasureRequest<'_>) -> Size {
        self.measure(req.text, req.style.font_size, req.style.font_weight, req.max_width)
    }
}

const DEFAULT_TEXT_MEASURE_CACHE_CAP: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct TextMeasureKey {
    text_hash: u64,
    text_len: usize,
    size_bits: u32,
    weight_bits: u32,
    family: FontFamilyKind,
    wrap: TextWrap,
    tabular_nums: bool,
    line_height_bits: Option<u32>,
    max_width_bits: Option<u32>,
    max_lines: u32,
}

#[derive(Clone, Debug)]
pub struct TextMeasureCache {
    entries: HashMap<TextMeasureKey, (Box<str>, Size)>,
    max_entries: usize,
}

impl Default for TextMeasureCache {
    fn default() -> Self { Self::new() }
}

impl TextMeasureCache {
    pub fn new() -> Self { Self::with_capacity(DEFAULT_TEXT_MEASURE_CACHE_CAP) }

    pub fn with_capacity(max_entries: usize) -> Self {
        Self { entries: HashMap::new(), max_entries: max_entries.max(1) }
    }

    pub fn measure(&mut self, measurer: &mut dyn TextMeasurer, req: TextMeasureRequest<'_>) -> Size {
        let key = TextMeasureKey {
            text_hash: fnv1a_bytes(req.text.as_bytes()),
            text_len: req.text.len(),
            size_bits: f32_key(req.style.font_size),
            weight_bits: f32_key(req.style.font_weight),
            family: req.style.family,
            wrap: req.style.wrap,
            tabular_nums: req.style.tabular_nums,
            line_height_bits: req.style.line_height.map(f32_key),
            max_width_bits: req.max_width.map(f32_key),
            max_lines: req.max_lines.unwrap_or(0),
        };
        if let Some((cached, size)) = self.entries.get(&key) && cached.as_ref() == req.text {
            return *size;
        }
        let size = measurer.measure_styled(req);
        if self.entries.len() >= self.max_entries {
            self.entries.clear();
        }
        self.entries.insert(key, (req.text.into(), size));
        size
    }

    pub fn clear(&mut self) { self.entries.clear(); }
    pub fn len(&self) -> usize { self.entries.len() }
    pub fn is_empty(&self) -> bool { self.entries.is_empty() }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

impl Edges {
    pub const fn all(v: f32) -> Self { Self { top: v, right: v, bottom: v, left: v } }
    pub fn horizontal(self) -> f32 { self.left + self.right }
    pub fn vertical(self) -> f32 { self.top + self.bottom }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Radii(pub [f32; 4]);

impl Radii {
    pub const ZERO: Self = Self([0.0; 4]);
    pub const fn uniform(r: f32) -> Self { Self([r; 4]) }
    pub const fn new(tl: f32, tr: f32, br: f32, bl: f32) -> Self { Self([tl, tr, br, bl]) }
    pub fn capsule(rect: Rect) -> Self { Self::uniform(rect.width.min(rect.height).max(0.0) * 0.5) }
    pub fn inset(self, gap: f32) -> Self { Self(self.0.map(|r| if r > 0.0 { (r - gap).max(0.0) } else { r })) }
    pub fn scale(self, factor: f32) -> Self { Self(self.0.map(|r| r * factor)) }
    pub fn squared(self, corners: [bool; 4]) -> Self {
        Self(std::array::from_fn(|i| if corners[i] { 0. } else { self.0[i] }))
    }
    pub fn has_negative(self) -> bool { self.0.iter().any(|&r| r < 0.0) }

    pub fn clamped(self, width: f32, height: f32) -> Self {
        let [tl, tr, br, bl] = self.0.map(|r| r.max(0.0));
        let factor = [width / (tl + tr), width / (bl + br), height / (tl + bl), height / (tr + br)]
            .into_iter()
            .filter(|f| f.is_finite())
            .fold(1.0_f32, f32::min);
        Self([tl * factor, tr * factor, br * factor, bl * factor])
    }

    pub fn clamped_signed(self, width: f32, height: f32) -> Self {
        let [tl, tr, br, bl] = self.0.map(f32::abs);
        let factor = [width / (tl + tr), width / (bl + br), height / (tl + bl), height / (tr + br)]
            .into_iter()
            .filter(|f| f.is_finite())
            .fold(1.0_f32, f32::min);
        Self(self.0.map(|r| r * factor))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rotation {
    cos: f32,
    sin: f32,
}

impl Default for Rotation {
    fn default() -> Self { Self::IDENTITY }
}

impl Rotation {
    pub const IDENTITY: Self = Self { cos: 1., sin: 0. };

    pub fn degrees(angle: f32) -> Self {
        if angle == 0. || !angle.is_finite() { return Self::IDENTITY; }
        let (sin, cos) = angle.to_radians().sin_cos();
        Self { cos, sin }
    }

    pub fn shader_basis(self) -> [f32; 2] { [self.cos - 1., self.sin] }

    pub fn vector(self, [x, y]: [f32; 2]) -> [f32; 2] {
        [self.cos * x - self.sin * y, self.sin * x + self.cos * y]
    }

    pub fn about(self, point: [f32; 2], pivot: [f32; 2]) -> [f32; 2] {
        if self == Self::IDENTITY { return point; }
        let [x, y] = self.vector([point[0] - pivot[0], point[1] - pivot[1]]);
        [pivot[0] + x, pivot[1] + y]
    }

    pub fn move_center(self, rect: Rect, pivot: [f32; 2]) -> Rect {
        if self == Self::IDENTITY { return rect; }
        let dx = rect.x + rect.width * 0.5 - pivot[0];
        let dy = rect.y + rect.height * 0.5 - pivot[1];
        let [x, y] = self.vector([dx, dy]);
        rect.translate(x - dx, y - dy)
    }

    pub fn bounds(self, rect: Rect) -> Rect {
        if self == Self::IDENTITY { return rect; }
        let w = self.cos.abs() * rect.width + self.sin.abs() * rect.height;
        let h = self.sin.abs() * rect.width + self.cos.abs() * rect.height;
        Rect::new(rect.x + (rect.width - w) * 0.5, rect.y + (rect.height - h) * 0.5, w, h)
    }
}

impl Rect {
    pub fn shadow_bounds(self, offset: [f32; 2], blur_radius: f32, spread: f32) -> Rect {
        let margin = (blur_radius.max(0.) * 2.5).ceil() + spread.max(0.) + 2.;
        self.union(self.translate(offset[0], offset[1]).expand(margin))
    }

    pub const ZERO: Self = Self { x: 0.0, y: 0.0, width: 0.0, height: 0.0 };
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self { Self { x, y, width, height } }

    pub const fn from_size([width, height]: [f32; 2]) -> Self { Self::new(0.0, 0.0, width, height) }
    pub const fn from_array([x, y, width, height]: [f32; 4]) -> Self { Self::new(x, y, width, height) }

    pub fn from_min_max(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Self {
        Self { x: min_x, y: min_y, width: (max_x - min_x).max(0.0), height: (max_y - min_y).max(0.0) }
    }

    pub fn max_x(self) -> f32 { self.x + self.width }
    pub fn max_y(self) -> f32 { self.y + self.height }

    pub fn is_empty(self) -> bool {
        self.width <= 0.0
            || self.height <= 0.0
            || !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() { return other; }
        if other.is_empty() { return self; }
        Self::from_min_max(
            self.x.min(other.x),
            self.y.min(other.y),
            self.max_x().max(other.max_x()),
            self.max_y().max(other.max_y()),
        )
    }

    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() { return Self::ZERO; }
        let (x0, y0) = (self.x.max(other.x), self.y.max(other.y));
        let (x1, y1) = (self.max_x().min(other.max_x()), self.max_y().min(other.max_y()));
        if x1 <= x0 || y1 <= y0 { Self::ZERO } else { Self::from_min_max(x0, y0, x1, y1) }
    }

    pub fn inset(self, edges: Edges) -> Self {
        Self {
            x: self.x + edges.left,
            y: self.y + edges.top,
            width: (self.width - edges.horizontal()).max(0.0),
            height: (self.height - edges.vertical()).max(0.0),
        }
    }

    pub fn expand(self, margin: f32) -> Self {
        if self.is_empty() { return Self::ZERO; }
        Self {
            x: self.x - margin,
            y: self.y - margin,
            width: (self.width + margin * 2.0).max(0.0),
            height: (self.height + margin * 2.0).max(0.0),
        }
    }

    pub fn translate(self, dx: f32, dy: f32) -> Self { Self { x: self.x + dx, y: self.y + dy, ..self } }

    pub fn contains(self, point: [f32; 2]) -> bool {
        !self.is_empty() && point[0] >= self.x && point[0] < self.max_x() && point[1] >= self.y && point[1] < self.max_y()
    }

    pub fn scale(self, factor: f32) -> Self {
        Self { x: self.x * factor, y: self.y * factor, width: self.width * factor, height: self.height * factor }
    }

    pub fn scale_about_center(self, factor: f32) -> Self {
        let (w, h) = (self.width * factor, self.height * factor);
        Self::new(self.x + (self.width - w) * 0.5, self.y + (self.height - h) * 0.5, w, h)
    }

    pub fn to_pixel_rect(self, scale: f32, viewport: [u32; 2]) -> PixelRect {
        if self.is_empty() || scale <= 0.0 || viewport[0] == 0 || viewport[1] == 0 {
            return PixelRect::EMPTY;
        }
        let (max_w, max_h) = (viewport[0] as f32, viewport[1] as f32);
        PixelRect::from_bounds(
            (self.x * scale).floor().clamp(0.0, max_w) as u32,
            (self.y * scale).floor().clamp(0.0, max_h) as u32,
            (self.max_x() * scale).ceil().clamp(0.0, max_w) as u32,
            (self.max_y() * scale).ceil().clamp(0.0, max_h) as u32,
        )
    }

    pub const fn to_array(self) -> [f32; 4] { [self.x, self.y, self.width, self.height] }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub const EMPTY: Self = Self { x: 0, y: 0, width: 0, height: 0 };
    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self { Self { x, y, width, height } }

    const fn from_bounds(min_x: u32, min_y: u32, max_x: u32, max_y: u32) -> Self {
        if max_x <= min_x || max_y <= min_y { Self::EMPTY } else { Self { x: min_x, y: min_y, width: max_x - min_x, height: max_y - min_y } }
    }

    pub const fn full(viewport: [u32; 2]) -> Self { Self { x: 0, y: 0, width: viewport[0], height: viewport[1] } }
    pub(crate) const fn min_x(self) -> u32 { self.x }
    pub(crate) const fn min_y(self) -> u32 { self.y }
    pub const fn max_x(self) -> u32 { self.x.saturating_add(self.width) }
    pub const fn max_y(self) -> u32 { self.y.saturating_add(self.height) }
    pub const fn is_empty(self) -> bool { self.width == 0 || self.height == 0 }
    pub const fn area(self) -> u64 { self.width as u64 * self.height as u64 }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() { return other; }
        if other.is_empty() { return self; }
        Self::from_bounds(self.x.min(other.x), self.y.min(other.y), self.max_x().max(other.max_x()), self.max_y().max(other.max_y()))
    }

    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() { return Self::EMPTY; }
        Self::from_bounds(self.x.max(other.x), self.y.max(other.y), self.max_x().min(other.max_x()), self.max_y().min(other.max_y()))
    }

    pub fn align_16(self, viewport: [u32; 2]) -> Self {
        if self.is_empty() || viewport[0] == 0 || viewport[1] == 0 { return Self::EMPTY; }
        let c = self.intersect(Self::full(viewport));
        if c.is_empty() { return Self::EMPTY; }
        Self::from_bounds(
            c.x & !15,
            c.y & !15,
            c.max_x().div_ceil(16).saturating_mul(16).min(viewport[0]),
            c.max_y().div_ceil(16).saturating_mul(16).min(viewport[1]),
        )
    }
}
