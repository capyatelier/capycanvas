#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size {
    pub width: f32,
    pub height: f32,
}

impl Size {
    pub const fn new(width: f32, height: f32) -> Self {
        Self { width, height }
    }
}

/// Shared text measurement contract implemented once for `ctk` and `ctk-render`.
pub trait TextMeasurer {
    fn measure(&mut self, text: &str, font_size: f32, font_weight: f32, max_width: Option<f32>) -> Size;
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Edges {
    top: f32,
    right: f32,
    bottom: f32,
    left: f32,
}

impl Edges {
    pub const fn all(v: f32) -> Self {
        Self {
            top: v,
            right: v,
            bottom: v,
            left: v,
        }
    }

    pub fn horizontal(self) -> f32 {
        self.left + self.right
    }

    pub fn vertical(self) -> f32 {
        self.top + self.bottom
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Radii(pub [f32; 4]);

impl Radii {
    pub const ZERO: Self = Self([0.0; 4]);

    pub const fn uniform(r: f32) -> Self {
        Self([r; 4])
    }

    pub const fn new(tl: f32, tr: f32, br: f32, bl: f32) -> Self {
        Self([tl, tr, br, bl])
    }

    pub fn scale(self, factor: f32) -> Self {
        Self(self.0.map(|r| r * factor))
    }

    pub fn clamped(self, width: f32, height: f32) -> Self {
        let [tl, tr, br, bl] = self.0.map(|r| r.max(0.0));
        let factor = [
            width / (tl + tr),
            width / (bl + br),
            height / (tl + bl),
            height / (tr + br),
        ]
        .into_iter()
        .filter(|f| f.is_finite())
        .fold(1.0_f32, f32::min);
        Self([tl * factor, tr * factor, br * factor, bl * factor])
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };

    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn from_min_max(min_x: f32, min_y: f32, max_x: f32, max_y: f32) -> Self {
        Self {
            x: min_x,
            y: min_y,
            width: (max_x - min_x).max(0.0),
            height: (max_y - min_y).max(0.0),
        }
    }

    const fn min_x(self) -> f32 {
        self.x
    }

    const fn min_y(self) -> f32 {
        self.y
    }

    pub fn max_x(self) -> f32 {
        self.x + self.width
    }

    pub fn max_y(self) -> f32 {
        self.y + self.height
    }

    pub fn is_empty(self) -> bool {
        self.width <= 0.0
            || self.height <= 0.0
            || !self.x.is_finite()
            || !self.y.is_finite()
            || !self.width.is_finite()
            || !self.height.is_finite()
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let min_x = self.min_x().min(other.min_x());
        let min_y = self.min_y().min(other.min_y());
        let max_x = self.max_x().max(other.max_x());
        let max_y = self.max_y().max(other.max_y());
        Self::from_min_max(min_x, min_y, max_x, max_y)
    }

    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() {
            return Self::ZERO;
        }
        let min_x = self.min_x().max(other.min_x());
        let min_y = self.min_y().max(other.min_y());
        let max_x = self.max_x().min(other.max_x());
        let max_y = self.max_y().min(other.max_y());
        if max_x <= min_x || max_y <= min_y {
            Self::ZERO
        } else {
            Self::from_min_max(min_x, min_y, max_x, max_y)
        }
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
        if self.is_empty() {
            return Self::ZERO;
        }
        Self {
            x: self.x - margin,
            y: self.y - margin,
            width: (self.width + margin * 2.0).max(0.0),
            height: (self.height + margin * 2.0).max(0.0),
        }
    }

    pub fn translate(self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            ..self
        }
    }

    pub fn contains(self, point: [f32; 2]) -> bool {
        !self.is_empty()
            && point[0] >= self.x
            && point[0] < self.max_x()
            && point[1] >= self.y
            && point[1] < self.max_y()
    }

    pub fn scale(self, factor: f32) -> Self {
        Self {
            x: self.x * factor,
            y: self.y * factor,
            width: self.width * factor,
            height: self.height * factor,
        }
    }

    pub fn to_pixel_rect(self, scale: f32, viewport: [u32; 2]) -> PixelRect {
        if self.is_empty() || scale <= 0.0 || viewport[0] == 0 || viewport[1] == 0 {
            return PixelRect::EMPTY;
        }
        let max_w = viewport[0] as f32;
        let max_h = viewport[1] as f32;
        let x0 = (self.min_x() * scale).floor().clamp(0.0, max_w) as u32;
        let y0 = (self.min_y() * scale).floor().clamp(0.0, max_h) as u32;
        let x1 = (self.max_x() * scale).ceil().clamp(0.0, max_w) as u32;
        let y1 = (self.max_y() * scale).ceil().clamp(0.0, max_h) as u32;
        PixelRect::from_bounds(x0, y0, x1, y1)
    }

    pub const fn to_array(self) -> [f32; 4] {
        [self.x, self.y, self.width, self.height]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub const EMPTY: Self = Self {
        x: 0,
        y: 0,
        width: 0,
        height: 0,
    };

    pub const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    const fn from_bounds(min_x: u32, min_y: u32, max_x: u32, max_y: u32) -> Self {
        if max_x <= min_x || max_y <= min_y {
            Self::EMPTY
        } else {
            Self {
                x: min_x,
                y: min_y,
                width: max_x - min_x,
                height: max_y - min_y,
            }
        }
    }

    pub const fn full(viewport: [u32; 2]) -> Self {
        Self {
            x: 0,
            y: 0,
            width: viewport[0],
            height: viewport[1],
        }
    }

    pub(crate) const fn min_x(self) -> u32 {
        self.x
    }

    pub(crate) const fn min_y(self) -> u32 {
        self.y
    }

    pub const fn max_x(self) -> u32 {
        self.x.saturating_add(self.width)
    }

    pub const fn max_y(self) -> u32 {
        self.y.saturating_add(self.height)
    }

    pub const fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub const fn area(self) -> u64 {
        self.width as u64 * self.height as u64
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let min_x = self.min_x().min(other.min_x());
        let min_y = self.min_y().min(other.min_y());
        let max_x = self.max_x().max(other.max_x());
        let max_y = self.max_y().max(other.max_y());
        Self::from_bounds(min_x, min_y, max_x, max_y)
    }

    pub fn intersect(self, other: Self) -> Self {
        if self.is_empty() || other.is_empty() {
            return Self::EMPTY;
        }
        let min_x = self.min_x().max(other.min_x());
        let min_y = self.min_y().max(other.min_y());
        let max_x = self.max_x().min(other.max_x());
        let max_y = self.max_y().min(other.max_y());
        Self::from_bounds(min_x, min_y, max_x, max_y)
    }

    pub fn align_16(self, viewport: [u32; 2]) -> Self {
        if self.is_empty() || viewport[0] == 0 || viewport[1] == 0 {
            return Self::EMPTY;
        }
        let clamped = self.intersect(Self::full(viewport));
        if clamped.is_empty() {
            return Self::EMPTY;
        }
        let min_x = clamped.min_x() & !15;
        let min_y = clamped.min_y() & !15;
        let max_x = clamped.max_x().div_ceil(16).saturating_mul(16).min(viewport[0]);
        let max_y = clamped.max_y().div_ceil(16).saturating_mul(16).min(viewport[1]);
        Self::from_bounds(min_x, min_y, max_x, max_y)
    }
}
