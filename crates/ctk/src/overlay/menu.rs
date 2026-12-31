use ctk_scene::{Radii, Rect, SceneTransaction, TextAlign, TextTruncate};

use crate::interaction::Interaction;
use crate::overlay::popup_scene;
use crate::overlay::stack::{PopoverSurface, PopupItemLayout, PopupModel};
use crate::paint::PaintCtx;
use crate::style::{Border, FocusRing, MenuCatalog, MenuStyle, TypeStyle};

pub struct MenuPopup<'a, C, M, A> {
    pub class: C,
    pub popup: &'a PopupModel<M, A>,
    pub scale: f32,
}

impl<C: Copy, M, A> MenuPopup<'_, C, M, A> {
    pub fn paint<T, O, Th: MenuCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        self.paint_at(ctx, theme, [0.0, 0.0], self.popup.keyboard_focus());
    }

    pub fn paint_at<T, O, Th: MenuCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        origin: [f32; 2],
        focus_visible: bool,
    ) {
        let [w, h] = self.popup.logical_size.map(|v| v.max(1) as f32);
        let base = theme.menu_style(self.class, ctx.tone, Interaction::NONE);
        let surface = PopoverSurface::new(Rect::new(origin[0], origin[1], w, h), None, &base);
        self.paint_pane(ctx, theme, &surface, &base, focus_visible);
    }

    pub(super) fn paint_pane<T, O, Th: MenuCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, surface: &PopoverSurface, base: &MenuStyle, focus_visible: bool,
    ) {
        surface.paint(ctx, base);
        let pane = surface.outline.rect;
        let rows = self.popup.row_clip(pane);
        ctx.with_clip(rows, Radii::uniform(base.surface.radius).inset(rows.y - pane.y), |ctx| self.paint_rows(ctx, theme, base, pane, focus_visible));
    }

    fn paint_rows<T, O, Th: MenuCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, base: &MenuStyle, pane: Rect, focus_visible: bool,
    ) {
        let (ox, oy, w, h) = (pane.x, pane.y - self.popup.scroll_y, pane.width, pane.height);
        for &sep_y in &self.popup.separator_ys {
            let sep = Rect::new(
                ox + base.pad_x,
                oy + sep_y - 0.5,
                (w - base.pad_x * 2.0).max(0.),
                1.0,
            );
            ctx.declare(sep)
                .radii(Radii::uniform(0.5))
                .fill(base.separator_color)
                .finish();
        }
        let active = self.popup.painted_highlight();
        for item in self.popup.items.iter().filter(|item| item.rect.max_y() > self.popup.scroll_y && item.rect.y < self.popup.scroll_y + h) {
            let is_highlighted = active == Some(item.index);
            let state = Interaction::NONE.with(Interaction::HOVER, is_highlighted);
            paint_menu_item(ctx, self.class, item, [ox, oy], state, is_highlighted && focus_visible, theme);
        }
    }

    pub fn scene<Th: MenuCatalog<Class = C>>(&self, theme: &Th, curve: ctk_scene::CornerCurve) -> SceneTransaction {
        popup_scene(self.popup.logical_size, self.scale, curve, |ctx, hits| {
            self.paint(ctx, theme);
            let [w,h] = self.popup.logical_size;
            let style = theme.menu_style(self.class, ctx.tone, Interaction::NONE);
            PopoverSurface::new(Rect::new(0., 0., w as f32, h as f32), None, &style)
                .outline.input_rects(ctx.corner_curve(), |rect| { hits.push(rect, true, None); });
        })
    }
}


fn paint_check_row<A, T, O>(ctx: &mut PaintCtx<'_, T, O>, item: &PopupItemLayout<A>, rect: Rect, style: &MenuStyle, row: &crate::MenuCheckRow) {
    if row.fill.0[3] > 0.0 {
        ctx.declare(rect).radii(Radii::uniform(row.radius)).fill(row.fill).finish();
    }
    let check = &row.check;
    let size = check.box_size.min(rect.height);
    let box_r = Rect::new(rect.x + row.pad_x, rect.y + (rect.height - size) * 0.5, size, size);
    ctx.declare(box_r).radii(Radii::uniform(check.box_radius)).fill(check.box_fill).border(check.box_border).finish();
    if item.selected.is_some_and(crate::ChoiceIndicator::active) {
        ctx.declare(box_r).icon(check.check_icon, check.check_color, Some(check.check_size.min(size))).finish();
    }
    let label_x = box_r.max_x() + check.gap;
    let label = Rect::new(label_x, rect.y + (rect.height - check.label_text.line_height) * 0.5, (rect.max_x() - row.pad_x - label_x).max(0.), check.label_text.line_height);
    ctx.declare(label)
        .text(item.label.as_str(), check.label_text, if item.enabled { check.label_color } else { style.text_color }, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
}

pub(super) fn resolve_menu_item_state<A>(
    item: &PopupItemLayout<A>,
    state: Interaction,
    focus_visible: bool,
) -> Interaction {
    let interactive = item.is_interactive();
    state
        .with(Interaction::HOVER, interactive && state.contains(Interaction::HOVER))
        .with(Interaction::PRESSED, interactive && state.contains(Interaction::PRESSED))
        .with(Interaction::FOCUS_VISIBLE, interactive && focus_visible)
        .with(Interaction::SELECTED, item.selected.is_some_and(crate::ChoiceIndicator::active))
        .with(Interaction::DISABLED, !item.enabled && !item.heading)
}

fn paint_picture_item<A, T, O>(ctx: &mut PaintCtx<'_, T, O>, item: &PopupItemLayout<A>, picture: super::PopupPicture, rect: Rect, state: Interaction, style: &MenuStyle) {
    let chosen = state.contains(Interaction::SELECTED);
    let focus_ring = state.contains(Interaction::FOCUS_VISIBLE).then_some(FocusRing { color: style.check_color, width: 2.0, offset: -2.0 });
    let border = if chosen { Border { width: 2.0, color: style.check_color } } else { Border::NONE };
    ctx.declare(rect).radii(Radii::uniform(style.item_radius)).fill(style.item_fill).border(border).focus_ring(focus_ring).finish();
    let detail_height = |ctx: &mut PaintCtx<'_, T, O>, width: f32| item.detail.as_ref().map_or(0.0, |detail| ctx.measure_text(detail, style.shortcut_text, Some(width)).height);
    let [width, height] = picture.size;
    let label = style.text.line_height;
    let (image, text) = if picture.above {
        let image = Rect::new(rect.x + style.item_pad_x, rect.y + ((rect.height - height - label) * 0.5).round(), width, height);
        (image, Rect::new(image.x, image.max_y(), rect.width - 2.0 * style.item_pad_x, label))
    } else {
        let image = Rect::new(rect.x + style.item_pad_x, rect.y + ((rect.height - height) * 0.5).round(), width, height);
        let x = image.max_x() + style.shortcut_gap;
        let room = (rect.max_x() - style.item_pad_x - x).max(0.0);
        let text = label + detail_height(ctx, room);
        (image, Rect::new(x, rect.y + ((rect.height - text) * 0.5).round(), room, text))
    };
    if let Some(texture) = picture.texture { ctx.declare(image).image(texture, picture.uv, style.text_color).finish(); }
    let name = if item.detail.is_some() { TypeStyle { weight: 700.0, ..style.text } } else { style.text };
    ctx.declare(Rect { height: label, ..text }).text(item.label.as_str(), name, style.text_color, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    if let Some(detail) = &item.detail {
        ctx.declare(Rect::new(text.x, text.y + label, text.width, text.height - label)).text(detail.as_str(), style.shortcut_text, style.text_color, TextAlign::Start).max_lines(None).finish();
    }
}

pub(super) fn paint_menu_item<C: Copy, A, T, O, Th: MenuCatalog<Class = C>>(
    ctx: &mut PaintCtx<'_, T, O>,
    class: C,
    item: &PopupItemLayout<A>,
    origin: [f32; 2],
    state: Interaction,
    focus_visible: bool,
    theme: &Th,
) {
    let state = resolve_menu_item_state(item, state, focus_visible);
    let item_rect = item.rect.translate(origin[0], origin[1]);
    let style = theme.menu_style(class, ctx.tone, state);
    if item.heading {
        let heading_style = TypeStyle {
            size: style.shortcut_text.size,
            line_height: style.shortcut_text.line_height,
            weight: 600.0,
        };
        let rect = Rect::new(
            item_rect.x + style.item_pad_x,
            item_rect.y + (item_rect.height - heading_style.line_height) * 0.5,
            (item_rect.width - 2. * style.item_pad_x).max(0.),
            heading_style.line_height,
        );
        ctx.declare(rect)
            .text(item.label.as_str(), heading_style, style.shortcut_color, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
        return;
    }
    if let Some(row) = style.check_row.filter(|_| item.is_check_row()) {
        paint_check_row(ctx, item, item_rect, &style, &row);
        return;
    }
    if let Some(picture) = item.picture {
        paint_picture_item(ctx, item, picture, item_rect, state, &style);
        return;
    }
    let focus_ring = (style.item_focus_ring && state.contains(Interaction::FOCUS_VISIBLE)).then_some(FocusRing {
        color: style.check_color,
        width: 2.0,
        offset: 1.0,
    });
    let fill = if item.is_filled() { style.chosen_fill } else { style.item_fill };
    if fill.0[3] > 0.0 || focus_ring.is_some() {
        let mut el = ctx.declare(item_rect).radii(Radii::uniform(style.item_radius));
        if fill.0[3] > 0.0 {
            el = el.fill(fill);
        }
        el.focus_ring(focus_ring).finish();
    }
    let check_tint = if item.enabled { style.check_color } else { style.text_color };
    let icon_tint = if item.enabled { style.icon_color } else { style.text_color };
    let shortcut_tint = style.shortcut_color;
    let gutter_y = item_rect.y + (item_rect.height - style.icon_size) * 0.5;
    let first_r = Rect::new(item_rect.x + style.item_pad_x, gutter_y, style.icon_size, style.icon_size);
    let slots = u8::from(item.indicator_gutter) + u8::from(item.icon.is_some());
    if item.indicator_gutter {
        match item.selected {
            Some(crate::ChoiceIndicator::Check(true)) => { ctx.declare(first_r).icon(style.check_icon, check_tint, None).finish(); }
            Some(crate::ChoiceIndicator::Radio(true)) if style.radio_as_check => { ctx.declare(first_r).icon(style.check_icon, check_tint, None).finish(); }
            Some(crate::ChoiceIndicator::Radio(active)) if !style.radio_as_check => {
                let ring = style.radio_ring_diameter;
                let center = [first_r.max_x() - ring * 0.5, first_r.y + first_r.height * 0.5];
                let centered = |d: f32| Rect::new(center[0] - d * 0.5, center[1] - d * 0.5, d, d);
                ctx.declare(centered(ring)).circle().border(style.radio_ring).finish();
                if active {
                    let d = style.radio_diameter;
                    ctx.declare(centered(d)).circle().fill(check_tint).finish();
                }
            }
            _ => {}
        }
    }
    if let Some(icon) = item.icon {
        let dx = if item.indicator_gutter { style.icon_size + style.gutter_gap } else { 0. };
        let icon_r = first_r.translate(dx, 0.);
        ctx.declare(icon_r).icon_id(icon, icon_tint, None).finish();
        if item.icon_mark.is_some() {
            ctx.corner_dot(Rect::new(icon_r.x + (icon_r.width - item_rect.height) * 0.5, item_rect.y, item_rect.height, item_rect.height), icon_tint);
        }
    }
    let indent = style.check_row.map_or(0.0, |row| row.label_indent);
    let label_x = item_rect.x + style.label_offset(slots) + if slots == 0 { indent } else { 0.0 };
    let end = item_rect.max_x() - style.item_pad_x;
    let right_reserve = if item.has_submenu {
        style.icon_size + 6.
    } else if let Some(sc) = &item.shortcut {
        let sc_w = ctx.measure_text(sc.as_str(), style.shortcut_text, None).width;
        (sc_w + style.shortcut_gap).min((end - label_x).max(0.))
    } else {
        0.
    };
    let (label_w, label_h) = ((end - right_reserve - label_x).max(0.), style.text.line_height);
    ctx.declare(Rect::new(label_x, item_rect.y + (item_rect.height - label_h) * 0.5, label_w, label_h))
        .text(item.label.as_str(), style.text, style.text_color, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
    if item.has_submenu {
        let ar = Rect::new(
            end - style.icon_size + style.arrow_outset,
            item_rect.y + (item_rect.height - style.icon_size) * 0.5,
            style.icon_size,
            style.icon_size,
        );
        ctx.declare(ar).icon(style.submenu_icon, style.submenu_color, None).finish();
    } else if let Some(sc) = &item.shortcut {
        let (sc_w, sc_h) = ((right_reserve - style.shortcut_gap).max(0.), style.shortcut_text.line_height);
        ctx.declare(Rect::new(
            end - sc_w,
            item_rect.y + (item_rect.height - sc_h) * 0.5,
            sc_w,
            sc_h,
        ))
        .text(sc.as_str(), style.shortcut_text, shortcut_tint, TextAlign::End)
        .max_lines(Some(1))
        .finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::stack::PopupItemSpec;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone};
    use ctk_scene::{DrawCmd, IconId};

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
        assert_eq!(focused.surface.tint, rest.surface.tint);
        assert_ne!(selected.item_fill, rest.item_fill);
        assert_ne!(disabled.text_color, rest.text_color);

        let mut save = PopupItemSpec::command("Save", Some(1u32));
        save.shortcut = Some("Ctrl+S".into());
        save.selected = Some(crate::ChoiceIndicator::Check(true));
        let mut stack = crate::PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(Rect::new(0.0, 0.0, 400.0, 300.0));
        stack.open_menu("file", "File".into(), vec![vec![save]], Rect::new(0.0, 0.0, 40.0, 24.0), &rest, 0);
        stack.hover_menu_item(Some((0, Some(0))));
        let scene = MenuPopup {
            class: DefaultClass,
            popup: stack.root_menu().unwrap(),
            scale: 1.0,
        }
        .scene(&theme, ctk_scene::CornerCurve::SQUIRCLE);
        assert!(scene.display_list.commands.len() >= 5);
        assert!(scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::ShadowSdf { .. })));
    }

    #[test]
    fn menu_paints_a_menu_wide_check_gutter_inline_icons_headings_disabled_dim_focus_ring_and_light_surface() {
        let light = DefaultTheme::light();
        let dark = DefaultTheme::dark();
        let light_style = light.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let dark_style = dark.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        assert_ne!(light_style.surface.tint, dark_style.surface.tint);

        let heading = PopupItemSpec::heading("View");
        let mut checked = PopupItemSpec::command("Grid", Some(1u32));
        checked.selected = Some(crate::ChoiceIndicator::Check(true));
        checked.icon = Some(IconId::from_static("view-grid"));
        let sibling = PopupItemSpec::command("Rulers", Some(2u32));
        let mut disabled = PopupItemSpec::command("Export", Some(3u32));
        disabled.enabled = false;
        disabled.shortcut = Some("Ctrl+E".into());
        disabled.icon = Some(IconId::from_static("document-export"));

        let mut stack = crate::PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        let viewport = Rect::new(0.0, 0.0, 400.0, 300.0);
        stack.set_viewport(viewport);
        stack.open_menu(
            "view",
            "View".into(),
            vec![vec![heading, checked, sibling], vec![disabled]],
            Rect::new(10.0, 30.0, 60.0, 26.0),
            &light_style,
            0,
        );
        stack.handle_menu_key(
            &crate::KeyPress { keysym: crate::text_edit::KEYSYM_HOME, utf8: String::new(), modifiers: Default::default() },
            &light_style,
            viewport,
            1,
        );
        let scene = MenuPopup {
            class: DefaultClass,
            popup: stack.root_menu().unwrap(),
            scale: 1.0,
        }
        .scene(&light, ctk_scene::CornerCurve::SQUIRCLE);

        let surface_fill = scene.display_list.commands.iter().find_map(|c| match c {
            DrawCmd::Popover { fill, .. } => Some(*fill),
            _ => None,
        });
        assert_eq!(surface_fill, Some(light_style.surface.tint.0));
        assert!(scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::ShadowSdf { .. })));
        assert!(scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::StrokeQuad { .. })));

        let grid_x = scene.display_list.commands.iter().find_map(|c| match c {
            DrawCmd::TextRun(run) if run.text.as_ref() == "Grid" => Some(run.rect.x),
            _ => None,
        });
        let rulers_x = scene.display_list.commands.iter().find_map(|c| match c {
            DrawCmd::TextRun(run) if run.text.as_ref() == "Rulers" => Some(run.rect.x),
            _ => None,
        });
        assert_eq!(grid_x, rulers_x);
        let export_x = scene.display_list.commands.iter().find_map(|c| match c {
            DrawCmd::TextRun(run) if run.text.as_ref() == "Export" => Some(run.rect.x),
            _ => None,
        });
        assert_eq!(export_x.zip(grid_x).map(|(e, g)| e - g), Some(light_style.icon_size + 6.));
        assert!(!scene.display_list.commands.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "view-grid")));

        let export_icon_alpha = scene.display_list.commands.iter().find_map(|c| match c {
            DrawCmd::Icon { icon, tint, .. } if icon.as_str() == "document-export" => Some(tint[3]),
            _ => None,
        });
        assert!(export_icon_alpha.is_some_and(|a| a < light_style.icon_color.0[3]));
        let shortcut_alpha = scene.display_list.commands.iter().find_map(|c| match c {
            DrawCmd::TextRun(run) if run.text.as_ref() == "Ctrl+E" => Some(run.color[3]),
            _ => None,
        });
        assert!(shortcut_alpha.is_some_and(|a| a < light_style.shortcut_color.0[3]));
    }
}
