use ctk_scene::{Radii, Rect, TextAlign};

use crate::paint::PaintCtx;
use crate::style::{ToastCatalog, ToastStyle};

pub fn toast_banner_rect(viewport: [f32; 2], _style: &ToastStyle) -> Rect {
    let w = (viewport[0] - 48.0).clamp(220.0, 520.0);
    let h = 36.0;
    Rect::new(((viewport[0] - w) * 0.5).round(), (viewport[1] - h - 18.0).max(8.0).round(), w, h)
}

#[derive(Clone, Copy, Debug)]
pub struct ToastBanner<'a, C> { pub class: C, pub rect: Rect, pub message: &'a str }

impl<C: Copy> ToastBanner<'_, C> {
    pub fn paint<T, O, Th: ToastCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.toast_style(self.class, ctx.tone);
        ctx.record_damage(self.rect);
        ctx.declare(self.rect).radii(Radii::uniform(style.radius)).fill(style.fill).border(style.border).finish();
        let th = style.text.line_height;
        ctx.declare(Rect::new(self.rect.x + 14.0, self.rect.y + (self.rect.height - th) * 0.5, (self.rect.width - 28.0).max(8.0), th))
            .text(self.message, style.text, style.text_color, TextAlign::Center).max_lines(Some(1)).finish();
    }
}
