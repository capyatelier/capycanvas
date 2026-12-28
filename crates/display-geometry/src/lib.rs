#![forbid(unsafe_code)]

pub mod curve;
pub use curve::CornerCurve;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrawableTarget {
    pub generation: u64,
    pub quarter_turns: u32,
}

pub fn physical_to_buffer_extent(physical: [u32; 2], quarter_turns: u32) -> [u32; 2] {
    if quarter_turns.is_multiple_of(2) {
        physical
    } else {
        [physical[1], physical[0]]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OutputScale(f64);

impl OutputScale {
    pub const ONE: Self = Self(1.0);

    pub fn new(factor: impl Into<f64>) -> Self {
        let factor = factor.into();
        let gpu_factor = factor as f32;
        Self(if gpu_factor.is_finite() && gpu_factor > 0.0 { factor } else { 1.0 })
    }

    pub fn physical_extent(self, logical: [u32; 2]) -> [u32; 2] {
        logical.map(|n| (f64::from(n.max(1)) * self.0).round().max(1.0) as u32)
    }

    pub fn logical_extent(self, physical: [u32; 2]) -> [i32; 2] {
        physical.map(|n| (f64::from(n) / self.0).round().max(1.0) as i32)
    }

    pub const fn factor(self) -> f32 {
        self.0 as f32
    }
}

impl Default for OutputScale {
    fn default() -> Self {
        Self::ONE
    }
}

pub trait PointHitTest: std::fmt::Debug + Send + Sync {
    fn contains(&self, point: [f32; 2]) -> bool;
}

#[derive(Clone, Debug)]
pub struct SharedHitTest(pub std::sync::Arc<dyn PointHitTest>);
impl SharedHitTest {
    pub fn new(hit: impl PointHitTest + 'static) -> Self { Self(std::sync::Arc::new(hit)) }
    pub fn contains(&self, point: [f32; 2]) -> bool { self.0.contains(point) }
}
impl PartialEq for SharedHitTest {
    fn eq(&self, other: &Self) -> bool { std::sync::Arc::ptr_eq(&self.0, &other.0) }
}
