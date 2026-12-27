use layer_core::{AssetId, BrushTip, tip_masks::MAX_STORED_TIP_SIDE};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TipBounds {
    pub extent: [u32; 2],
    pub min: [u32; 2],
    pub max: [u32; 2],
}

impl TipBounds {
    pub const FULL: Self = Self { extent: [0, 0], min: [0, 0], max: [0, 0] };

    pub fn of_tip(tip: &BrushTip, known: impl Fn(&AssetId) -> Option<Self>) -> Arc<[Self]> {
        Self::of_tip_within(tip, MAX_STORED_TIP_SIDE, known)
    }

    pub fn of_tip_within(tip: &BrushTip, max_side: u32, known: impl Fn(&AssetId) -> Option<Self>) -> Arc<[Self]> {
        let mut bounds = tip.assets().iter().map(known).collect::<Option<Vec<_>>>().unwrap_or_default();
        if bounds.len() > 1 {
            let side = bounds.iter().map(|b| b.side()).max().unwrap().clamp(1, max_side.max(1));
            for b in &mut bounds { *b = b.resized(side); }
        }
        bounds.into()
    }

    pub(crate) fn side(self) -> u32 { self.extent[0].max(self.extent[1]) }

    fn resized(self, side: u32) -> Self {
        if self.extent.contains(&0) { return Self { extent: [side; 2], min: [0; 2], max: [side; 2] }; }
        if self.extent == [side; 2] || self.min[0] >= self.max[0] { return Self { extent: [side; 2], ..self }; }
        let axis = |a: usize| {
            let (s, e) = (f64::from(side), f64::from(self.extent[a]));
            if side < self.extent[a] {
                let lo = (f64::from(self.min[a]) * s / e).floor().clamp(0.0, s) as u32;
                let hi = (f64::from(self.max[a]) * s / e).ceil().clamp(0.0, s) as u32;
                (lo, hi)
            } else {
                let to = |edge: f64| (edge * s / e - 0.5).clamp(0.0, s);
                (to(f64::from(self.min[a]) - 0.5).floor() as u32, to(f64::from(self.max[a]) + 0.5).ceil() as u32)
            }
        };
        let ((x0, x1), (y0, y1)) = (axis(0), axis(1));
        Self { extent: [side; 2], min: [x0, y0], max: [x1, y1] }
    }

    pub fn of_bytes(bytes: &[u8], width: u32, height: u32) -> Self {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || bytes.len() < w.saturating_mul(h) { return Self::FULL; }
        let (mut min, mut max) = ([width, height], [0u32; 2]);
        for (y, row) in bytes[..w * h].chunks_exact(w).enumerate() {
            if let Some(first) = row.iter().position(|&b| b != 0) {
                let last = row.iter().rposition(|&b| b != 0).unwrap() + 1;
                min = [min[0].min(first as u32), min[1].min(y as u32)];
                max = [max[0].max(last as u32), y as u32 + 1];
            }
        }
        Self { extent: [width, height], min: [min[0].min(max[0]), min[1].min(max[1])], max }
    }

    pub fn local_rect(self, lod: f32) -> Option<[f32; 4]> {
        if self.extent[0] == 0 || self.extent[1] == 0 || !lod.is_finite() || lod < 0.0 {
            return Some([-1.0, -1.0, 1.0, 1.0]);
        }
        if self.min[0] >= self.max[0] || self.min[1] >= self.max[1] { return None; }
        let max_lvl = (32 - self.extent[0].max(self.extent[1]).leading_zeros()).saturating_sub(1);
        let levels = [(lod.floor() as u32).min(max_lvl), (lod.ceil() as u32).min(max_lvl)];
        let axis = |a: usize| {
            let uv = levels.into_iter().fold([1.0f32, 0.0f32], |[lo_u, hi_u], level| {
                let shift = level.min(31);
                let dim = (self.extent[a] >> shift).max(1);
                if dim == 1 { return [0.0, 1.0]; }
                let (lo, hi) = (self.min[a] >> shift, self.max[a].div_ceil(1u32 << shift).min(dim));
                [lo_u.min(((lo as f32 - 2.0) / dim as f32).clamp(0.0, 1.0)), hi_u.max(((hi as f32 + 2.0) / dim as f32).clamp(0.0, 1.0))]
            });
            [2.0 * uv[0] - 1.0, 2.0 * uv[1] - 1.0]
        };
        let ([lx0, lx1], [ly0, ly1]) = (axis(0), axis(1));
        Some([lx0, ly0, lx1, ly1])
    }
}
