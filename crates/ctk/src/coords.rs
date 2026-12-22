use std::marker::PhantomData;

pub use display_geometry::OutputScale;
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
pub struct DisplayDensity {
    logical_px_per_mm: f32,
}

impl DisplayDensity {
    pub const MM_PER_INCH: f32 = 25.4;
    pub const DESKTOP_LOGICAL_PPI: f32 = 96.0;
    pub const WEB_LOGICAL_PPI: f32 = 160.0;
    pub const ANDROID_FALLBACK_LOGICAL_PPI: f32 = 160.0;
    pub const IOS_PHONE_LOGICAL_PPI: f32 = 163.0;
    pub const IOS_PAD_LOGICAL_PPI: f32 = 132.0;
    pub const DEFAULT: Self = Self { logical_px_per_mm: Self::DESKTOP_LOGICAL_PPI / Self::MM_PER_INCH };

    pub fn from_logical_ppi(ppi: f32) -> Self {
        if ppi.is_finite() && ppi > 0.0 {
            Self { logical_px_per_mm: ppi / Self::MM_PER_INCH }
        } else {
            Self::DEFAULT
        }
    }

    pub fn from_physical_ppi(physical_ppi: f32, scale: f64) -> Self {
        if physical_ppi.is_finite() && physical_ppi > 0.0 && scale.is_finite() && scale > 0.0 {
            Self::from_logical_ppi((f64::from(physical_ppi) / scale) as f32)
        } else {
            Self::DEFAULT
        }
    }

    pub fn from_android_dpi(xdpi: f32, ydpi: f32, density: f64) -> Self {
        let sane = |dpi: f32| dpi.is_finite() && (50.0..=1200.0).contains(&dpi);
        let physical_ppi = match (sane(xdpi), sane(ydpi)) {
            (true, true) => 0.5 * (xdpi + ydpi),
            (true, false) => xdpi,
            (false, true) => ydpi,
            (false, false) => return Self::from_logical_ppi(Self::ANDROID_FALLBACK_LOGICAL_PPI),
        };
        if density.is_finite() && density > 0.0 {
            Self::from_physical_ppi(physical_ppi, density)
        } else {
            Self::from_logical_ppi(Self::ANDROID_FALLBACK_LOGICAL_PPI)
        }
    }

    pub const fn logical_px_per_mm(self) -> f32 {
        self.logical_px_per_mm
    }

    pub fn mm_to_logical_px(self, mm: f32) -> f32 {
        mm * self.logical_px_per_mm
    }

    pub fn logical_px_to_mm(self, logical_px: f32) -> f32 {
        logical_px / self.logical_px_per_mm
    }
}

impl Default for DisplayDensity {
    fn default() -> Self {
        Self::DEFAULT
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

    #[test]
    fn display_density_converts_logical_px_and_mm_across_platforms() {
        let desktop = DisplayDensity::default();
        assert!((desktop.logical_px_per_mm() - 96.0 / 25.4).abs() < 1e-4);
        assert!((desktop.mm_to_logical_px(5.0) - 18.8976).abs() < 1e-3);
        assert!((desktop.logical_px_to_mm(desktop.mm_to_logical_px(5.0)) - 5.0).abs() < 1e-4);

        let note10 = DisplayDensity::from_android_dpi(401.0, 401.0, 2.625);
        assert!((note10.logical_px_per_mm() - (401.0 / 2.625) / 25.4).abs() < 1e-4);
        assert!((note10.mm_to_logical_px(5.0) - 30.071).abs() < 0.01);
        assert_eq!(
            DisplayDensity::from_android_dpi(0.0, f32::NAN, 2.625),
            DisplayDensity::from_logical_ppi(DisplayDensity::ANDROID_FALLBACK_LOGICAL_PPI),
        );
        assert_eq!(
            DisplayDensity::from_android_dpi(401.0, 0.0, 2.625),
            DisplayDensity::from_physical_ppi(401.0, 2.625),
        );

        let web = DisplayDensity::from_logical_ppi(DisplayDensity::WEB_LOGICAL_PPI);
        assert!((web.mm_to_logical_px(5.0) - 5.0 * 160.0 / 25.4).abs() < 1e-3);
        let iphone = DisplayDensity::from_logical_ppi(DisplayDensity::IOS_PHONE_LOGICAL_PPI);
        let ipad = DisplayDensity::from_logical_ppi(DisplayDensity::IOS_PAD_LOGICAL_PPI);
        assert!(iphone.mm_to_logical_px(5.0) > ipad.mm_to_logical_px(5.0));
        assert!(ipad.mm_to_logical_px(5.0) > desktop.mm_to_logical_px(5.0));
    }
}
