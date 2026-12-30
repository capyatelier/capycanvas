use ctk::{Border, Button, Interaction, PaintCtx};
use ctk_scene::{Rect, Size, TextAlign};

use super::controls::{paint_text_styled, reset_dot_reserve};
use super::number_row::PanelPopover;
use crate::theme::{CapyMetrics, CapyTheme};

pub struct SettingsBarPopoverRow {
    pub row: Rect, pub eye: Rect, pub icon: Rect, pub label: Rect, pub label_span: Rect, pub control: Rect, pub grip: Rect,
}
impl SettingsBarPopoverRow {
    pub fn square_control(&self) -> Rect { Rect::new(self.control.x, self.control.y, self.control.height, self.control.height) }
}

#[derive(Clone, Copy)]
pub struct SettingsBarEditAction<'a> { pub icon: Option<&'static str>, pub label: &'a str, pub changed: bool }

#[derive(Clone, Copy)]
pub struct SettingsBarRowDecoration<'a> {
    pub icon: Option<&'static str>, pub label: &'a str, pub visible: bool, pub dragged: bool, pub enabled: bool, pub eye_state: Interaction,
}

#[derive(Clone, Copy, Default)]
pub struct SettingsBarPopoverOptions<'a> {
    pub has_position: bool, pub touch_targets: bool, pub has_toggle: bool,
    pub edit: Option<SettingsBarEditAction<'a>>, pub bottom_extra: f32, pub keep_clear: Option<Rect>,
}

pub struct SettingsBarPopover {
    pub outline: ctk_scene::PopupOutline, pub reset: Rect, pub list: Rect, pub divider: Option<Rect>,
    pub position_row: Option<Rect>, pub toggle: Option<Rect>, pub edit: Option<Rect>,
    pub content_height: f32, pub body_height: f32, pub pitch: f32, row_height: f32, touch_targets: bool,
}

impl SettingsBarPopover {
    pub const WIDTH: f32 = 455.0;
    const TOUCH_TARGET: f32 = 44.0;
    const PAD_Y: f32 = 10.0;
    const KEEP_CLEAR_ROWS: usize = 6;

    pub fn target(&self, rect: Rect) -> Rect {
        if !self.touch_targets { return rect; }
        let (w, h) = (rect.width.max(Self::TOUCH_TARGET), rect.height.max(Self::TOUCH_TARGET));
        Rect::new(rect.x - (w - rect.width) * 0.5, rect.y - (h - rect.height) * 0.5, w, h)
    }

    pub fn phone_header_band(theme: &CapyTheme) -> f32 {
        theme.metrics.drawer.padding + theme.metrics.typography.header.line_height.max(theme.metrics.control_height)
    }

    fn metrics(m: &CapyMetrics, count: usize, options: SettingsBarPopoverOptions<'_>) -> (f32, f32, f32, f32, f32, f32) {
        let (row_height, pitch) = (m.control_height + m.spacing.sm + 2.0, m.control_height + m.spacing.md + 2.0);
        let content_height = if count == 0 { 0.0 } else { count as f32 * pitch - (pitch - row_height) };
        let header_h = m.typography.header.line_height.max(m.control_height);
        let has_section = options.has_position || options.has_toggle;
        let divider_h = if has_section { m.spacing.md + 1.0 + m.spacing.sm } else { 0.0 };
        let pos_h = if !options.has_position { 0.0 } else if options.touch_targets { 88.0 } else { m.control_height };
        let between_h = if options.has_position && options.has_toggle { m.spacing.xs } else { 0.0 };
        let toggle_h = if options.has_toggle { m.control_height } else { 0.0 };
        let body_height = content_height + divider_h + pos_h + between_h + toggle_h + options.bottom_extra.max(0.0);
        (row_height, pitch, content_height, header_h, pos_h, body_height)
    }

    pub fn natural_height(m: &CapyMetrics, pad_y: f32, count: usize, options: SettingsBarPopoverOptions<'_>) -> f32 {
        let (_, _, _, header_h, _, body_height) = Self::metrics(m, count, options);
        pad_y + header_h + m.spacing.md + body_height + pad_y
    }

    fn usable_bounds(viewport: Rect, options: SettingsBarPopoverOptions<'_>) -> Rect {
        let Some(free) = options.keep_clear else { return viewport; };
        let top = free.y.max(viewport.y);
        Rect::new(viewport.x, top, viewport.width, (free.max_y().min(viewport.max_y()) - top).max(0.0))
    }

    pub fn layout(theme: &CapyTheme, opener: Rect, viewport: Rect, count: usize, options: SettingsBarPopoverOptions<'_>) -> Size {
        let usable = Self::usable_bounds(viewport, options);
        let natural = Self::natural_height(&theme.metrics, Self::PAD_Y, count, options);
        let height = if options.keep_clear.is_some() {
            let menu = theme.popup_menu_style(crate::CapyMenu::Button, None);
            let margin = theme.metrics.spacing.panel_inset;
            let chrome = (margin + menu.surface.border.width) * 2.0;
            let room = (opener.y - (usable.y + margin)).max((usable.max_y() - margin) - opener.max_y());
            let fit = (room - menu.anchor_gap - chrome).max(theme.metrics.control_height * 3.0);
            let six = Self::natural_height(&theme.metrics, Self::PAD_Y, Self::KEEP_CLEAR_ROWS, SettingsBarPopoverOptions::default());
            natural.min((room * 0.5).max(six).min(fit))
        } else {
            natural
        };
        Size::new(Self::WIDTH.min((usable.width - 24.0).max(240.0)), height)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, opener: Rect, viewport: Rect, title: &str, reset_label: &str, count: usize, options: SettingsBarPopoverOptions<'_>) -> Self {
        let usable = Self::usable_bounds(viewport, options);
        let size = Self::layout(theme, opener, viewport, count, options);
        let surface = PanelPopover::paint(ctx, theme, opener, usable, size.width, size.height);
        Self { outline: surface.outline, ..Self::paint_in(ctx, theme, surface.content, Self::PAD_Y, 8.0, [Self::PAD_Y; 2], title, reset_label, count, options) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_in<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, c: Rect, pad_x: f32, list_pad_x: f32, [pad_y, pad_bottom]: [f32; 2],
        title: &str, reset_label: &str, count: usize, options: SettingsBarPopoverOptions<'_>,
    ) -> Self {
        let m = &theme.metrics;
        let (row_height, pitch, content_height, header_h, pos_h, body_height) = Self::metrics(m, count, options);
        let has_section = options.has_position || options.has_toggle;
        let button_y = c.y + pad_y + (header_h - m.control_height) * 0.5;
        let edit = options.edit.map(|edit| {
            let w = super::controls::tool_action_button_width(ctx, theme, edit.icon, edit.label, true, edit.changed);
            Rect::new(c.max_x() - pad_x - w, button_y, w, m.control_height)
        });
        let reset_w = theme.button_natural_width(crate::CapyButton::Ghost, ctx.tone, |s| ctx.measure_text(reset_label, s, None).width.ceil());
        let reset_end = edit.map_or(c.max_x() - pad_x, |edit| edit.x - m.spacing.sm);
        let reset = Rect::new(reset_end - reset_w, button_y, reset_w, m.control_height);
        let heading = Rect::new(c.x + pad_x, c.y + pad_y + (header_h - m.typography.header.line_height) * 0.5, (reset.x - m.spacing.sm - (c.x + pad_x)).max(0.0), m.typography.header.line_height);
        paint_text_styled(ctx, heading, title, m.typography.header, theme.palette.text, TextAlign::Start, Some(1));
        let body_y = c.y + pad_y + header_h + m.spacing.md;
        let list = Rect::new(c.x + list_pad_x, body_y, (c.width - list_pad_x * 2.0).max(0.0), (c.max_y() - body_y - pad_bottom).max(0.0));
        let mut cursor_y = list.y + content_height;
        let divider = has_section.then(|| {
            let div_y = cursor_y + m.spacing.md;
            let div = Rect::new(c.x + pad_x, div_y, (c.width - pad_x * 2.0).max(0.0), 1.0);
            cursor_y = div_y + 1.0 + m.spacing.sm;
            div
        });
        let position_row = options.has_position.then(|| {
            let r = Rect::new(c.x + list_pad_x, cursor_y, (c.width - list_pad_x * 2.0).max(0.0), pos_h);
            cursor_y = r.max_y();
            r
        });
        if options.has_position && options.has_toggle { cursor_y += m.spacing.xs; }
        let toggle = options.has_toggle.then(|| Rect::new(c.x + list_pad_x, cursor_y, (c.width - list_pad_x * 2.0).max(0.0), m.control_height));
        Self { outline: ctk_scene::PopupOutline::rectangular(c), reset, list, divider, position_row, toggle, edit, content_height, body_height, pitch, row_height, touch_targets: options.touch_targets }
    }

    pub fn paint_divider<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        if let Some(div) = self.divider { ctx.declare(div).fill(theme.palette.divider).finish(); }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_position_row<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: Rect, label: &str, active: usize, states: [Interaction; 6], touch_targets: bool,
    ) -> [Rect; 6] {
        let (m, c) = (&theme.metrics, &theme.palette);
        let (gap, mark_w) = (2.0, 18.0);
        let mark_h = ((m.control_height - gap) * 0.5).floor().max(6.0);
        let (hit_w, hit_h, hit_gap) = if touch_targets { (Self::TOUCH_TARGET, Self::TOUCH_TARGET, 0.0) } else { (mark_w, mark_h, gap) };
        let x0 = (row.max_x() - if touch_targets { 0.0 } else { 2.0 } - (3.0 * hit_w + 2.0 * hit_gap)).max(row.x);
        let y0 = row.y + (row.height - (2.0 * hit_h + hit_gap)) * 0.5;
        let hits = std::array::from_fn(|i| Rect::new(x0 + (i % 3) as f32 * (hit_w + hit_gap), y0 + (i / 3) as f32 * (hit_h + hit_gap), hit_w, hit_h));
        let text_x = Self::columns(theme, row, true, false).label.x;
        let lh = m.typography.body.line_height.min(row.height);
        let text_r = Rect::new(text_x, row.y + (row.height - lh) * 0.5, (hits[0].x - m.spacing.md - text_x).max(0.0), lh);
        paint_text_styled(ctx, text_r, label, m.typography.body, c.text, TextAlign::Start, Some(1));
        for (i, (&hit, state)) in hits.iter().zip(states).enumerate() {
            let cell = if touch_targets { Rect::new(hit.x + ((hit.width - mark_w) * 0.5).floor(), hit.y + ((hit.height - mark_h) * 0.5).floor(), mark_w, mark_h) } else { hit };
            let selected = i == active;
            let fill = if selected { c.accent } else if state.is_pressed() { c.control_active } else if state.is_hovered() { c.control_hover } else { c.control_fill };
            let border = if selected && theme.high_contrast { Border::new(c.accent_fg, m.border.standard) }
                else if theme.high_contrast { theme.high_contrast_border() }
                else if selected { Border::NONE } else { Border::new(c.border, m.border.standard) };
            let focus = ctk::ButtonCatalog::button_style(theme, crate::CapyButton::Ghost, ctx.tone, state).focus_ring;
            ctx.declare(cell).radius(m.radius.control.min(cell.height * 0.35)).fill(fill).border(border).focus_ring(focus).finish();
        }
        hits
    }

    pub fn paint_edit<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, edit: SettingsBarEditAction<'_>, state: Interaction) {
        let _ = super::controls::paint_tool_action_button(ctx, theme, rect, edit.icon, edit.label, true, edit.changed, state);
    }

    pub fn paint_reset<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, label: &str, state: Interaction) {
        let _ = Button::new(crate::CapyButton::Ghost, rect).label(label).state(state).paint(ctx, theme);
    }

    pub fn paint_toggle<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: Rect, checked: bool, label: &str, state: Interaction) {
        let columns = Self::columns(theme, row, true, false);
        let style = ctk::CheckboxCatalog::checkbox_style(theme, crate::CapyCheckbox::Standard, ctx.tone, state.with(Interaction::SELECTED, checked));
        let side = style.box_size.min(row.height);
        let box_x = columns.eye.x + (columns.eye.width - side) * 0.5;
        ctk::Checkbox { class: crate::CapyCheckbox::Standard, rect: Rect::new(box_x, row.y, side, row.height), checked, label: None, state }.paint(ctx, theme);
        let text_r = Rect::new(columns.label.x, row.y + (row.height - style.label_text.line_height) * 0.5, (row.max_x() - columns.label.x).max(0.0), style.label_text.line_height);
        ctx.declare(text_r).text(label, style.label_text, style.label_color, TextAlign::Start).max_lines(Some(1)).finish();
    }

    pub fn paint_check<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, checked: bool, state: Interaction) {
        ctk::Checkbox { class: crate::CapyCheckbox::Compact, rect, checked, label: None, state }.paint(ctx, theme);
    }

    pub fn row(&self, theme: &CapyTheme, idx: usize, has_icon: bool, has_reset: bool) -> SettingsBarPopoverRow {
        Self::columns(theme, Rect::new(self.list.x, self.list.y + idx as f32 * self.pitch, self.list.width, self.row_height), has_icon, has_reset)
    }

    fn columns(theme: &CapyTheme, row: Rect, has_icon: bool, has_reset: bool) -> SettingsBarPopoverRow {
        let m = &theme.metrics;
        let (gap, h) = (m.spacing.sm, m.control_height.min(row.height));
        let cy = row.y + (row.height - h) * 0.5;
        let eye = Rect::new(row.x, cy, m.form.eye_width, h);
        let grip = Rect::new(row.max_x() - m.form.grip_width, cy, m.form.grip_width, h);
        let control_w = (146.0_f32).min((row.width * 0.44).max(96.0));
        let control = Rect::new((grip.x - gap - control_w).max(eye.max_x() + gap), cy, control_w, h);
        let mut lx = eye.max_x() + gap;
        let icon = if has_icon { let r = Rect::new(lx, row.y + (row.height - m.icon.md) * 0.5, m.icon.md, m.icon.md); lx = r.max_x() + gap; r } else { Rect::ZERO };
        let lh = m.typography.body.line_height.min(row.height);
        let label_y = row.y + (row.height - lh) * 0.5;
        let label_span = Rect::new(lx, label_y, (control.x - lx).max(0.0), lh);
        let reserve = if has_reset { reset_dot_reserve(theme) } else { 0.0 };
        let label = Rect::new(lx, label_y, (control.x - m.spacing.md - lx - reserve).max(0.0), lh);
        SettingsBarPopoverRow { row, eye, icon, label, label_span, control, grip }
    }

    pub fn paint_row_decoration<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: &SettingsBarPopoverRow, item: SettingsBarRowDecoration<'_>) {
        super::form::paint_eye_toggle(ctx, theme, row.eye, item.visible, true, item.eye_state);
        let base = if item.dragged { theme.palette.text.with_alpha(theme.metrics.form.drag_source_opacity) }
            else if item.visible { theme.palette.text } else { theme.palette.secondary_text };
        let fg = if item.enabled { base } else { base.with_alpha(base.0[3] * theme.metrics.form.disabled_opacity) };
        if let Some(icon) = item.icon && !row.icon.is_empty() { ctx.declare(row.icon).icon(icon, fg, Some(theme.metrics.icon.md)).finish(); }
        if !row.label.is_empty() { paint_text_styled(ctx, row.label, item.label, theme.metrics.typography.body, fg, TextAlign::Start, Some(1)); }
        super::form::paint_reorder_grip(ctx, theme, row.grip);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_drag_feedback<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, from_idx: usize, to_idx: usize, offset: [f32; 2], scroll_y: f32, label: &str) {
        let insert_y = (self.list.y + to_idx as f32 * self.pitch - scroll_y).clamp(self.list.y, self.list.max_y());
        let ghost = self.row(theme, from_idx, false, false).row.translate(offset[0], offset[1] - scroll_y);
        super::form::paint_reorder_feedback(ctx, theme, self.list, insert_y, ghost, label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_caps_keep_clear_at_half_room_or_six_rows_and_leaves_ordinary_natural() {
        let theme = CapyTheme::dark_default();
        let usable = Rect::new(0.0, 48.0, 1280.0, 740.0);
        let bottom_opener = Rect::new(600.0, 736.0, 36.0, 36.0);
        let top_opener = Rect::new(600.0, 60.0, 36.0, 36.0);
        let six = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarPopover::PAD_Y, 6, SettingsBarPopoverOptions::default());

        let ordinary = SettingsBarPopoverOptions { has_position: true, has_toggle: true, ..Default::default() };
        let keep_clear = SettingsBarPopoverOptions { keep_clear: Some(usable), ..ordinary };

        let natural_20 = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarPopover::PAD_Y, 20, ordinary);
        assert_eq!(SettingsBarPopover::layout(&theme, bottom_opener, usable, 20, ordinary).height, natural_20);

        let full_vp = Rect::new(0.0, 0.0, 1280.0, 820.0);
        let bottom_size = SettingsBarPopover::layout(&theme, bottom_opener, full_vp, 20, keep_clear);
        let top_size = SettingsBarPopover::layout(&theme, top_opener, full_vp, 20, keep_clear);
        assert!(bottom_size.height < natural_20 && bottom_size.height >= six);
        assert!(top_size.height < natural_20 && top_size.height >= six);
        assert!((bottom_size.height - top_size.height).abs() <= 4.0);

        let short_natural = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarPopover::PAD_Y, 3, keep_clear);
        assert_eq!(SettingsBarPopover::layout(&theme, bottom_opener, full_vp, 3, keep_clear).height, short_natural);

        let keyboard_usable = Rect::new(0.0, 48.0, 1000.0, 360.0);
        let keyboard_opener = Rect::new(480.0, 364.0, 36.0, 36.0);
        let kb_opts = SettingsBarPopoverOptions { keep_clear: Some(keyboard_usable), ..ordinary };
        let keyboard_size = SettingsBarPopover::layout(&theme, keyboard_opener, keyboard_usable, 20, kb_opts);
        assert!(keyboard_size.height <= keyboard_opener.y - keyboard_usable.y);
        assert!(keyboard_size.height >= theme.metrics.control_height * 3.0);

        let mid_usable = Rect::new(0.0, 48.0, 1000.0, 520.0);
        let mid_opener = Rect::new(480.0, 520.0, 36.0, 36.0);
        let mid_opts = SettingsBarPopoverOptions { keep_clear: Some(mid_usable), ..ordinary };
        let mid_size = SettingsBarPopover::layout(&theme, mid_opener, mid_usable, 20, mid_opts);
        assert_eq!(mid_size.height, six);
    }
}
