use ctk_scene::{Radii, Rect, SceneTransaction, TextAlign, TextTruncate};

use crate::interaction::Interaction;
use crate::overlay::popup_scene;
use crate::overlay::stack::{PopupItemLayout, PopupModel};
use crate::paint::PaintCtx;
use crate::style::{MenuCatalog, TypeStyle};

pub struct MenuPopup<'a, C, M, A> {
    pub class: C,
    pub popup: &'a PopupModel<M, A>,
    pub hovered_item: Option<usize>,
    pub scale: f32,
}

impl<C: Copy, M, A> MenuPopup<'_, C, M, A> {
    pub fn paint<T, O, Th: MenuCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        let base = theme.menu_style(self.class, ctx.tone, Interaction::NONE);
        let (w, h) = (
            self.popup.logical_size[0].max(1) as f32,
            self.popup.logical_size[1].max(1) as f32,
        );
        ctx.declare(Rect::new(0.0, 0.0, w, h))
            .radii(Radii::uniform(base.surface_radius))
            .fill(base.surface_fill)
            .border(base.surface_border)
            .finish();
        for &sep_y in &self.popup.separator_ys {
            let sep = Rect::new(
                base.pad_x + 4.0,
                sep_y - 0.5,
                (w - base.pad_x * 2.0 - 8.0).max(8.0),
                1.0,
            );
            ctx.declare(sep).radii(Radii::uniform(0.5)).fill(base.separator_color).finish();
        }
        for item in &self.popup.items {
            let state = Interaction::NONE
                .with(Interaction::HOVER, self.hovered_item == Some(item.index) && !item.heading)
                .with(Interaction::SELECTED, item.selected == Some(true))
                .with(Interaction::DISABLED, !item.enabled && !item.heading);
            paint_menu_item(
                ctx,
                self.class,
                item,
                self.popup.has_leading_gutter,
                state,
                theme,
            );
        }
    }

    pub fn scene<Th: MenuCatalog<Class = C>>(&self, theme: &Th) -> SceneTransaction {
        popup_scene(self.popup.logical_size, self.scale, |ctx| self.paint(ctx, theme))
    }
}

fn paint_menu_item<C: Copy, A, T, O, Th: MenuCatalog<Class = C>>(
    ctx: &mut PaintCtx<'_, T, O>,
    class: C,
    item: &PopupItemLayout<A>,
    has_leading_gutter: bool,
    state: Interaction,
    theme: &Th,
) {
    let style = theme.menu_style(class, ctx.tone, state);
    if item.heading {
        let heading_style = TypeStyle {
            size: style.shortcut_text.size,
            line_height: style.shortcut_text.line_height,
            weight: 600.0,
        };
        let rect = Rect::new(
            item.rect.x + 10.0,
            item.rect.y + (item.rect.height - heading_style.line_height) * 0.5,
            (item.rect.width - 20.0).max(16.0),
            heading_style.line_height,
        );
        ctx.declare(rect)
            .text(item.label.as_str(), heading_style, style.shortcut_color, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
        return;
    }
    if style.item_fill.0[3] > 0.0 {
        ctx.declare(item.rect)
            .radii(Radii::uniform(style.item_radius))
            .fill(style.item_fill)
            .finish();
    }
    let gutter_r = Rect::new(
        item.rect.x + 8.0,
        item.rect.y + (item.rect.height - style.icon_size) * 0.5,
        style.icon_size,
        style.icon_size,
    );
    if item.selected == Some(true) {
        ctx.declare(gutter_r).icon(style.check_icon, style.check_color, None).finish();
    } else if let Some(icon) = item.icon {
        let tint = if item.enabled { style.icon_color } else { style.text_color };
        ctx.declare(gutter_r).icon_id(icon, tint, None).finish();
    }
    let label_x = if has_leading_gutter { gutter_r.max_x() + 6.0 } else { item.rect.x + 10.0 };
    let right_reserve = if item.has_submenu {
        style.icon_size + 12.0
    } else if let Some(sc) = &item.shortcut {
        let sc_w = ctx.measure_text(sc.as_str(), style.shortcut_text, None).width;
        (sc_w + 16.0).min(item.rect.width * 0.42)
    } else {
        10.0
    };
    let (label_w, label_h) = ((item.rect.max_x() - right_reserve - label_x).max(16.0), style.text.line_height);
    ctx.declare(Rect::new(label_x, item.rect.y + (item.rect.height - label_h) * 0.5, label_w, label_h))
        .text(item.label.as_str(), style.text, style.text_color, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    if item.has_submenu {
        let ar = Rect::new(
            item.rect.max_x() - style.icon_size - 6.0,
            item.rect.y + (item.rect.height - style.icon_size) * 0.5,
            style.icon_size,
            style.icon_size,
        );
        ctx.declare(ar).icon(style.submenu_icon, style.icon_color, None).finish();
    } else if let Some(sc) = &item.shortcut {
        let (sc_w, sc_h) = ((right_reserve - 8.0).max(12.0), style.shortcut_text.line_height);
        ctx.declare(Rect::new(
            item.rect.max_x() - sc_w - 8.0,
            item.rect.y + (item.rect.height - sc_h) * 0.5,
            sc_w,
            sc_h,
        ))
        .text(sc.as_str(), style.shortcut_text, style.shortcut_color, TextAlign::End)
        .max_lines(Some(1))
        .finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::stack::PopupItemSpec;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};

    #[test]
    fn menu_resolves_all_five_interaction_states_and_renders_scene() {
        let theme = DefaultTheme::dark();
        let rest = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.item_fill, rest.item_fill);
        assert_ne!(pressed.item_fill, hover.item_fill);
        assert_eq!(focused.surface_fill, rest.surface_fill);
        assert_ne!(selected.item_fill, rest.item_fill);
        assert_ne!(disabled.text_color, rest.text_color);

        let mut save = PopupItemSpec::command("Save", Some(1u32));
        save.shortcut = Some("Ctrl+S".into());
        save.selected = Some(true);
        let model = PopupModel::from_sections(
            1,
            "file",
            "File".into(),
            vec![vec![save]],
            Rect::new(0.0, 0.0, 40.0, 24.0),
            &rest,
            0,
        );
        let scene = MenuPopup {
            class: DefaultClass,
            popup: &model,
            hovered_item: Some(0),
            scale: 1.0,
        }
        .scene(&theme);
        assert!(scene.display_list.commands.len() >= 4);
    }
}
