use ctk_scene::{Radii, Rect, SceneTransaction, TextAlign};

use crate::overlay::popup_scene;
use crate::overlay::stack::{PopupKind, PopupModel};
use crate::paint::PaintCtx;
use crate::style::TooltipCatalog;

pub struct TooltipPopup<'a, C, M, A> { pub class: C, pub popup: &'a PopupModel<M, A>, pub scale: f32 }

impl<C: Copy, M, A> TooltipPopup<'_, C, M, A> {
    pub fn paint<T, O, Th: TooltipCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.tooltip_style(self.class, ctx.tone);
        let (w, h) = (self.popup.logical_size[0].max(1) as f32, self.popup.logical_size[1].max(1) as f32);
        ctx.declare(Rect::new(0.0, 0.0, w, h)).radii(Radii::uniform(style.radius)).fill(style.surface_fill).border(style.surface_border).finish();
        if let PopupKind::Tooltip { text } = &self.popup.kind {
            let th = style.text.line_height;
            ctx.declare(Rect::new(9.0, (h - th) * 0.5, (w - 18.0).max(8.0), th))
                .text(text.as_str(), style.text, style.text_color, TextAlign::Center).max_lines(Some(1)).finish();
        }
    }

    pub fn scene<Th: TooltipCatalog<Class = C>>(&self, theme: &Th) -> SceneTransaction {
        popup_scene(self.popup.logical_size, self.scale, |ctx| self.paint(ctx, theme))
    }
}
