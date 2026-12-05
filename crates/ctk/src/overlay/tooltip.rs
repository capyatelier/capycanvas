use ctk_scene::{Radii, Rect, SceneTransaction, TextAlign};

use crate::overlay::popup_scene;
use crate::overlay::stack::{PopupKind, PopupModel};
use crate::paint::PaintCtx;
use crate::style::TooltipCatalog;

pub struct TooltipPopup<'a, C, M, A> {
    pub class: C,
    pub popup: &'a PopupModel<M, A>,
    pub scale: f32,
}

impl<C: Copy, M, A> TooltipPopup<'_, C, M, A> {
    pub fn paint<T, O, Th: TooltipCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let style = theme.tooltip_style(self.class, ctx.tone);
        let (w, h) = (
            self.popup.logical_size[0].max(1) as f32,
            self.popup.logical_size[1].max(1) as f32,
        );
        ctx.declare(Rect::new(0.0, 0.0, w, h))
            .radii(Radii::uniform(style.radius))
            .fill(style.surface_fill)
            .border(style.surface_border)
            .finish();
        if let PopupKind::Tooltip { text } = &self.popup.kind {
            let text_r = Rect::new(
                style.pad_x,
                style.pad_y,
                (w - style.pad_x * 2.0).max(8.0),
                (h - style.pad_y * 2.0).max(style.text.line_height),
            );
            ctx.declare(text_r)
                .text(text.as_str(), style.text, style.text_color, TextAlign::Start)
                .max_lines(Some(4))
                .finish();
        }
    }

    pub fn scene<Th: TooltipCatalog<Class = C>>(&self, theme: &Th) -> SceneTransaction {
        popup_scene(self.popup.logical_size, self.scale, |ctx, _| self.paint(ctx, theme))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::stack::TOOLTIP_ANCHOR_GAP;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};
    use ctk_scene::DrawCmd;

    #[test]
    fn tooltip_wraps_multiline_text_and_offsets_by_anchor_gap() {
        let theme = DefaultTheme::dark();
        let style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let anchor = Rect::new(40.0, 50.0, 36.0, 36.0);
        let short: PopupModel<&str, ()> = PopupModel::tooltip(1, "Brush".into(), anchor, &style, 0);
        let long: PopupModel<&str, ()> = PopupModel::tooltip(
            2,
            "Selects the paint brush tool and opens tool settings when tapped again in the header bar.".into(),
            anchor,
            &style,
            0,
        );
        assert!(long.logical_size[0] as f32 <= style.max_width + 1.0);
        assert!(long.logical_size[1] > short.logical_size[1]);
        let placed = short.placed_rect(Rect::new(0.0, 0.0, 800.0, 600.0));
        assert!((placed.y - (anchor.max_y() + TOOLTIP_ANCHOR_GAP)).abs() < 0.01);

        let scene = TooltipPopup { class: DefaultClass, popup: &long, scale: 1.0 }.scene(&theme);
        assert_eq!(scene.display_list.commands.len(), 2);
        assert!(matches!(&scene.display_list.commands[0], DrawCmd::QuadSdf { radii, .. } if radii.0[0] == style.radius));
        assert!(matches!(&scene.display_list.commands[1], DrawCmd::TextRun(run) if run.max_lines == Some(4)));
    }
}
