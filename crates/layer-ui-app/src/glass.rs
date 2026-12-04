pub use ctk::GlassSurfaceState;

use crate::hit::DrawerId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlassSurfaceId {
    HeaderBar(u32),
    Group(u32),
    CollapsedColumn(u32),
    Drawer(DrawerId),
    Bubble(u32),
}

pub type GlassOwnership = ctk::GlassOwnership<GlassSurfaceId>;
