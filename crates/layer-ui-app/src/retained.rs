use ctk::LocalHit;
use crate::hit::ComponentKey;

pub(crate) type CapyPaintCtx<'a> = ctk::PaintCtx<'a, LocalHit, ComponentKey>;
