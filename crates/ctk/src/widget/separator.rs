use ctk_scene::{Radii, Rect};

use crate::paint::PaintCtx;
use crate::style::SeparatorCatalog;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Separator<C> {
    pub class: C,
    pub rect: Rect,
}

impl<C: Copy> Separator<C> {
    pub fn paint<T, O, Th: SeparatorCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
    ) {
        let style = theme.separator_style(self.class, ctx.tone);
        ctx.declare(self.rect)
            .radii(Radii::uniform(style.radius))
            .fill(style.color)
            .finish();
    }
}
