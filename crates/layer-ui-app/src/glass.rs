pub use ctk::GlassSurfaceState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GlassSurfaceId {
    HeaderBar(u32),
    Group(u32),
    CollapsedColumn(u32),
    Drawer(u32),
    Bubble(u32),
}

pub type GlassOwnership = ctk::GlassOwnership<GlassSurfaceId>;
