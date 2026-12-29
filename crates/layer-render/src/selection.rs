//! Incremental selection painting uses resolved brush contacts, never a CPU raster.
use crate::{Dab, DabStyle};
use layer_core::Selection;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionPaintMode {
    Add,
    Subtract,
    Gray,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaintSettle {
    pub source: crate::RegionSource,
    pub marks: Arc<[u8]>,
    pub antialias: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PaintArea {
    pub region: [u32; 4],
    pub side: u32,
    pub cells: Arc<[f32]>,
    pub settle: Option<PaintSettle>,
}
impl PaintArea {
    pub fn grid(&self) -> [u32; 2] {
        crate::small_shape(self.region[2], self.region[3], (self.side / 4).max(1))
    }
    pub fn is_valid(&self) -> bool {
        let [_, _, rw, rh] = self.region;
        if rw == 0 || rh == 0 || rw > 65535 || rh > 65535 || self.side < 16 || !self.side.is_multiple_of(16) {
            return false;
        }
        let [vw, vh] = self.grid();
        let expected = (vw as usize).checked_mul(vh as usize);
        expected == Some(self.cells.len())
            && self.cells.iter().all(|v| v.is_finite())
            && self.settle.as_ref().is_none_or(|s| s.marks.len() == self.cells.len())
    }
}

/// Repeated updates with the same ID accumulate one gesture. Finish captures a
/// single immutable result; cancellation drops provisional coverage. The caller
/// drains that result before starting a gesture based on the resulting selection.
#[derive(Clone, Debug)]
pub struct SelectionPaint {
    pub id: u64,
    pub before: Arc<Selection>,
    pub mode: SelectionPaintMode,
    pub opacity: f32,
    pub gray: f32,
    pub style: DabStyle,
    pub gradient: Option<SelectionGradient>,
    pub dabs: Vec<Dab>,
    pub enclosed: Option<Arc<Selection>>,
    pub area: Option<Arc<PaintArea>>,
    pub finish: bool,
    pub restart: bool,
}
#[derive(Clone, Debug)]
pub struct SelectionGradient {
    pub start: layer_core::Point,
    pub end: layer_core::Point,
    pub gradient: layer_core::ScalarGradient,
    pub shape: layer_core::GradientShape,
    pub reverse: bool,
}
impl SelectionPaint {
    pub fn is_valid(&self) -> bool {
        [self.opacity, self.gray]
            .into_iter()
            .all(|v| v.is_finite() && (0. ..=1.).contains(&v))
            && self.before.validate().is_ok()
            && self.enclosed.as_ref().is_none_or(|s| s.validate().is_ok())
            && self.area.as_ref().is_none_or(|a| a.is_valid() && (a.settle.is_none() || self.finish))
            && !(self.area.is_some() && self.enclosed.is_some())
            && self.gradient.as_ref().is_none_or(|g| {
                [g.start.x, g.start.y, g.end.x, g.end.y]
                    .into_iter()
                    .all(f32::is_finite)
                    && g.start != g.end && (g.end.x-g.start.x).is_finite() && (g.end.y-g.start.y).is_finite()
                    && g.gradient.validate()
            })
            && self.style.execution == layer_core::BrushExecution::Dry
            && self.style.selection.is_none()
            && self.dabs.iter().all(|d| {
                d.center.x.is_finite()
                    && d.center.y.is_finite()
                    && d.radii.iter().all(|v| v.is_finite() && *v > 0.)
                    && d.rotation
                        .iter()
                        .chain(&d.texture_sign)
                        .chain(&d.motion)
                        .chain(&d.previous)
                        .chain(&d.material)
                        .chain(&d.contact)
                        .chain(&d.previous_contact)
                        .all(|v| v.is_finite())
                    && [d.flow, d.hardness, d.color_rgba_linear[3]]
                        .into_iter()
                        .all(|v| v.is_finite() && (0. ..=1.).contains(&v))
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionOverlay {
    pub active: bool,
    pub editing: Option<layer_core::authored::OccurrenceHandle>,
    /// Display-encoded color; independent of artwork space and mask strength.
    pub color: [f32; 4],
    pub protected: bool,
    /// Global polarity for saved masks, including those outside the editing target.
    pub saved_protected: bool,
}

#[derive(Clone, Debug)]
pub struct SelectionPaintResult {
    pub request_id: u64,
    pub pixels: Arc<layer_core::SelectionPixels>,
    /// Compared against normalized starting coverage on the GPU. An unchanged
    /// gesture preserves both the original representation and its undo history.
    pub changed: bool,
}
