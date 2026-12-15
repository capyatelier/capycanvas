use crate::hit::DrawerId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum GlassSurfaceId {
    Header,
    Group(u32),
    CollapsedColumn(u32),
    Bridge(u32),
    Drawer(DrawerId),
    Bubble(u32),
    CanvasViewInfo,
}
