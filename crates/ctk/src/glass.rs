use ctk_scene::{Radii, Rect};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StillBackdropRect {
    pub rect: Rect,
    pub radii: Radii,
}
