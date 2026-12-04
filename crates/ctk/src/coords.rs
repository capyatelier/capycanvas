use std::marker::PhantomData;

use ctk_scene::Rect;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WindowLogical;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ControlLocal;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PopupLocal;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PhysicalPx;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputScale(f32);

impl OutputScale {
    pub const ONE: Self = Self(1.0);

    pub fn new(factor: f32) -> Self {
        Self(if factor.is_finite() && factor > 0.0 { factor } else { 1.0 })
    }

    pub const fn factor(self) -> f32 {
        self.0
    }
}

impl Default for OutputScale {
    fn default() -> Self {
        Self::ONE
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextScale(f32);

impl TextScale {
    pub const ONE: Self = Self(1.0);

    pub fn new(factor: f32) -> Self {
        Self(if factor.is_finite() && factor > 0.0 { factor } else { 1.0 })
    }

    pub const fn factor(self) -> f32 {
        self.0
    }

    pub fn scale_px(self, logical_px: f32) -> f32 {
        logical_px * self.0
    }
}

impl Default for TextScale {
    fn default() -> Self {
        Self::ONE
    }
}

#[derive(Debug)]
pub struct Point<Space> {
    pub x: f32,
    pub y: f32,
    space: PhantomData<Space>,
}

impl<Space> Clone for Point<Space> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Space> Copy for Point<Space> {}

impl<Space> PartialEq for Point<Space> {
    fn eq(&self, other: &Self) -> bool {
        self.x == other.x && self.y == other.y
    }
}

impl<Space> Default for Point<Space> {
    fn default() -> Self {
        Self::ZERO
    }
}

impl<Space> Point<Space> {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0, space: PhantomData };

    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y, space: PhantomData }
    }

    pub const fn from_array(pos: [f32; 2]) -> Self {
        Self::new(pos[0], pos[1])
    }

    pub const fn to_array(self) -> [f32; 2] {
        [self.x, self.y]
    }

    pub fn distance_to(self, other: Self) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }

    pub fn translate(self, dx: f32, dy: f32) -> Self {
        Self::new(self.x + dx, self.y + dy)
    }
}

impl Point<WindowLogical> {
    pub fn to_local(self, origin: Rect) -> Point<ControlLocal> {
        Point::new(self.x - origin.x, self.y - origin.y)
    }

    pub fn to_popup_local(self, popup_rect: Rect) -> Point<PopupLocal> {
        Point::new(self.x - popup_rect.x, self.y - popup_rect.y)
    }

    pub fn to_physical(self, scale: OutputScale) -> Point<PhysicalPx> {
        Point::new(self.x * scale.factor(), self.y * scale.factor())
    }
}

impl Point<ControlLocal> {
    pub fn to_window(self, origin: Rect) -> Point<WindowLogical> {
        Point::new(self.x + origin.x, self.y + origin.y)
    }
}

impl Point<PopupLocal> {
    pub fn to_window(self, popup_rect: Rect) -> Point<WindowLogical> {
        Point::new(self.x + popup_rect.x, self.y + popup_rect.y)
    }
}

impl Point<PhysicalPx> {
    pub fn to_logical(self, scale: OutputScale) -> Point<WindowLogical> {
        let inv = 1.0 / scale.factor();
        Point::new(self.x * inv, self.y * inv)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinate_conversions_round_trip() {
        let scale = OutputScale::new(2.0);
        let origin = Rect::new(40.0, 20.0, 200.0, 300.0);
        let win = Point::<WindowLogical>::new(100.0, 80.0);
        let local = win.to_local(origin);
        assert_eq!(local.to_array(), [60.0, 60.0]);
        assert_eq!(local.to_window(origin), win);

        let popup = win.to_popup_local(origin);
        assert_eq!(popup.to_array(), [60.0, 60.0]);
        assert_eq!(popup.to_window(origin), win);

        let phys = win.to_physical(scale);
        assert_eq!(phys.to_array(), [200.0, 160.0]);
        assert_eq!(phys.to_logical(scale), win);
        assert_eq!(TextScale::new(1.25).scale_px(16.0), 20.0);
    }
}
