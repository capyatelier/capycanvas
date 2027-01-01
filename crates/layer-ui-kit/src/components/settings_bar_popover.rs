use ctk::{Button, Interaction, MenuCatalog, PaintCtx, TypeStyle};
use ctk_scene::{Rect, Size, TextAlign};

use super::controls::{paint_text_styled, reset_dot_reserve};
use super::number_row::PanelPopover;
use crate::theme::{CapyMetrics, CapyTheme};

pub struct SettingsBarPopoverRow {
    pub row: Rect, pub eye: Rect, pub action: Rect, pub icon: Rect, pub label: Rect, pub label_span: Rect, pub control: Rect, pub grip: Rect,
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

#[derive(Clone, Copy)]
pub struct SettingsBarCommandRow<'a> {
    pub icon: Option<&'static str>,
    pub label: &'a str,
    pub shortcut: Option<&'a str>,
    pub has_submenu: bool,
    pub visible: bool,
    pub dragged: bool,
    pub enabled: bool,
    pub eye_state: Interaction,
    pub action_state: Interaction,
}

#[derive(Clone, Copy, Default)]
pub struct SettingsBarPopoverOptions<'a> {
    pub touch_targets: bool, pub edit: Option<SettingsBarEditAction<'a>>, pub secondary_action: Option<&'a str>,
    pub bottom_extra: f32, pub keep_clear: Option<Rect>, pub overflow_at: Option<usize>, pub pinned_x: Option<f32>,
}

pub struct SettingsBarPopover {
    pub outline: ctk_scene::PopupOutline, pub reset: Rect, pub secondary: Option<Rect>, pub list: Rect, pub edit: Option<Rect>, edit_icon_only: bool,
    pub body_height: f32, pub pitch: f32, row_height: f32, touch_targets: bool,
    overflow_at: Option<usize>, overflow_height: f32, overflow_advance: f32,
}

#[derive(Clone, Copy)]
pub struct SettingsBarHeader { title: TypeStyle, title_inset: f32, top: f32, height: f32, gap: f32 }

impl SettingsBarHeader {
    fn popover(m: &CapyMetrics) -> Self {
        let (title, pad) = (m.typography.header, SettingsBarPopover::PAD_Y);
        Self { title, title_inset: pad, top: pad, height: title.line_height.max(m.control_height), gap: m.spacing.md }
    }

    pub fn drawer(m: &CapyMetrics) -> Self {
        Self { title: m.drawer.title, title_inset: m.drawer.title_inset(false), top: 0.0, height: m.drawer.header_height, gap: 0.0 }
    }

    fn total(&self) -> f32 { self.top + self.height + self.gap }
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

    fn metrics(m: &CapyMetrics, count: usize, options: SettingsBarPopoverOptions<'_>) -> (f32, f32, f32, f32, f32) {
        let (row_height, pitch) = (m.control_height + m.spacing.sm + 2.0, m.control_height + m.spacing.md + 2.0);
        let overflow_height = m.typography.caption.line_height.max(18.0);
        let overflow_advance = overflow_height + (pitch - row_height);
        let overflow_extra = if options.overflow_at.is_some_and(|cut| cut < count) { overflow_advance } else { 0.0 };
        let content_height = if count == 0 { 0.0 } else { count as f32 * pitch - (pitch - row_height) + overflow_extra };
        (row_height, pitch, content_height + options.bottom_extra.max(0.0), overflow_height, overflow_advance)
    }

    pub fn natural_height(m: &CapyMetrics, header: SettingsBarHeader, pad_bottom: f32, count: usize, options: SettingsBarPopoverOptions<'_>) -> f32 {
        header.total() + Self::metrics(m, count, options).2 + pad_bottom
    }

    fn usable_bounds(viewport: Rect, options: SettingsBarPopoverOptions<'_>) -> Rect {
        let Some(free) = options.keep_clear else { return viewport; };
        let top = free.y.max(viewport.y);
        Rect::new(viewport.x, top, viewport.width, (free.max_y().min(viewport.max_y()) - top).max(0.0))
    }

    pub fn layout(theme: &CapyTheme, opener: Rect, viewport: Rect, count: usize, options: SettingsBarPopoverOptions<'_>) -> Size {
        let usable = Self::usable_bounds(viewport, options);
        let natural = Self::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), Self::PAD_Y, count, options);
        let menu = theme.popup_menu_style(crate::CapyMenu::Button, None);
        let margin = theme.metrics.spacing.panel_inset;
        let chrome = (margin + menu.surface.border.width) * 2.0;
        let room = (opener.y - (usable.y + margin)).max((usable.max_y() - margin) - opener.max_y());
        let fit = (room - menu.anchor_gap - chrome).max(theme.metrics.control_height * 3.0);
        let height = if options.keep_clear.is_some() {
            let six = Self::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), Self::PAD_Y, Self::KEEP_CLEAR_ROWS, SettingsBarPopoverOptions::default());
            natural.min((room * 0.5).max(six).min(fit))
        } else {
            natural.min(fit)
        };
        Size::new(Self::WIDTH.min((usable.width - 24.0).max(240.0)), height)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, opener: Rect, viewport: Rect, title: &str, reset_label: &str, count: usize, options: SettingsBarPopoverOptions<'_>) -> Self {
        let usable = Self::usable_bounds(viewport, options);
        let size = Self::layout(theme, opener, viewport, count, options);
        let surface = PanelPopover::paint_at_x(ctx, theme, opener, usable, size.width, size.height, options.pinned_x);
        Self { outline: surface.outline, ..Self::paint_in(ctx, theme, surface.content, SettingsBarHeader::popover(&theme.metrics), [Self::PAD_Y, 8.0, Self::PAD_Y], title, reset_label, count, options) }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_in<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, c: Rect, header: SettingsBarHeader, [pad_x, list_pad_x, pad_bottom]: [f32; 3],
        title: &str, reset_label: &str, count: usize, options: SettingsBarPopoverOptions<'_>,
    ) -> Self {
        let m = &theme.metrics;
        let (row_height, pitch, body_height, overflow_height, overflow_advance) = Self::metrics(m, count, options);
        let centered = |height: f32| c.y + header.top + (header.height - height) * 0.5;
        let button_y = centered(m.control_height);
        let reset_w = theme.button_natural_width(crate::CapyButton::Ghost, ctx.tone, |s| ctx.measure_text(reset_label, s, None).width.ceil());
        let title_x = c.x + header.title_inset;
        let edit_w = options.edit.map(|edit| super::controls::tool_action_button_width(ctx, theme, edit.icon, edit.label, true, edit.changed));
        let title_end = title_x + ctx.measure_text(title, header.title, None).width.ceil();
        let edit_icon_only = options.edit.is_some_and(|edit| edit.icon.is_some())
            && edit_w.is_some_and(|w| title_end > c.max_x() - pad_x - w - reset_w - m.spacing.sm * 2.0);
        let edit = edit_w.map(|w| {
            let w = if edit_icon_only { m.icon.md + layer_ui::PANEL_CONTROL_METRICS.field_padding * 2.0 } else { w };
            Rect::new(c.max_x() - pad_x - w, button_y, w, m.control_height)
        });
        let reset_end = edit.map_or(c.max_x() - pad_x, |edit| edit.x - m.spacing.sm);
        let reset = Rect::new(reset_end - reset_w, button_y, reset_w, m.control_height);
        let secondary = options.secondary_action.map(|label| {
            let w = theme.button_natural_width(crate::CapyButton::Ghost, ctx.tone, |s| ctx.measure_text(label, s, None).width.ceil());
            Rect::new(reset.x - m.spacing.sm - w, button_y, w, m.control_height)
        });
        let line = header.title.line_height;
        let title_right = secondary.map_or(reset.x, |r| r.x) - m.spacing.sm;
        let heading = Rect::new(title_x, centered(line), (title_right - title_x).max(0.0), line);
        paint_text_styled(ctx, heading, title, header.title, theme.palette.text, TextAlign::Start, Some(1));
        let body_y = c.y + header.total();
        let list = Rect::new(c.x + list_pad_x, body_y, (c.width - list_pad_x * 2.0).max(0.0), (c.max_y() - body_y - pad_bottom).max(0.0));
        let overflow_at = options.overflow_at.filter(|&cut| cut < count);
        Self {
            outline: ctk_scene::PopupOutline::rectangular(c), reset, secondary, list, edit, edit_icon_only,
            body_height, pitch, row_height, touch_targets: options.touch_targets,
            overflow_at, overflow_height, overflow_advance,
        }
    }

    pub fn paint_edit<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, edit: SettingsBarEditAction<'_>, state: Interaction) {
        if let (true, Some(icon)) = (self.edit_icon_only, edit.icon) {
            Button::new(crate::CapyButton::PanelAction, rect).icon(icon).state(state).paint(ctx, theme);
            if edit.changed {
                let inset = (rect.height / 7.0).round();
                super::controls::paint_changed_dot(ctx, theme, [rect.max_x() - inset - super::controls::BRUSH_SETTING_DOT_SIZE, rect.y + inset]);
            }
        } else {
            let _ = super::controls::paint_tool_action_button(ctx, theme, rect, edit.icon, edit.label, true, edit.changed, state);
        }
    }

    pub fn paint_reset<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, label: &str, state: Interaction) {
        let _ = Button::new(crate::CapyButton::Ghost, rect).label(label).state(state).paint(ctx, theme);
    }

    pub fn paint_check<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, checked: bool, state: Interaction) {
        ctk::Checkbox { class: crate::CapyCheckbox::Compact, rect, checked, label: None, state }.paint(ctx, theme);
    }

    pub fn overflow_gap(&self) -> Option<(usize, f32)> {
        self.overflow_at.map(|cut| (cut, self.overflow_advance))
    }

    pub fn overflow_line_rect(&self) -> Option<Rect> {
        self.overflow_at.map(|cut| Rect::new(self.list.x, self.list.y + cut as f32 * self.pitch, self.list.width, self.overflow_height))
    }

    pub fn paint_overflow_line<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, label: &str) -> Option<Rect> {
        let rect = self.overflow_line_rect()?;
        let style = theme.metrics.typography.caption;
        let color = theme.palette.standalone_accent;
        let pad_x = theme.metrics.spacing.sm;
        let gap = theme.metrics.spacing.sm;
        let text_w = ctx.measure_text(label, style, None).width.ceil().min((rect.width - pad_x * 2.0).max(0.0));
        let text_x = rect.x + (rect.width - text_w) * 0.5;
        let text_y = rect.y + (rect.height - style.line_height) * 0.5;
        let line_h = 1.5;
        let line_y = (rect.y + (rect.height - line_h) * 0.5).round();
        let left_w = (text_x - gap - (rect.x + pad_x)).max(0.0);
        if left_w > 0.0 {
            ctx.declare(Rect::new(rect.x + pad_x, line_y, left_w, line_h)).fill(color).finish();
        }
        let right_x = text_x + text_w + gap;
        let right_w = (rect.max_x() - pad_x - right_x).max(0.0);
        if right_w > 0.0 {
            ctx.declare(Rect::new(right_x, line_y, right_w, line_h)).fill(color).finish();
        }
        paint_text_styled(ctx, Rect::new(text_x, text_y, text_w, style.line_height), label, style, color, TextAlign::Center, Some(1));
        Some(rect)
    }

    fn row_y(&self, idx: usize) -> f32 {
        self.list.y + idx as f32 * self.pitch + if self.overflow_at.is_some_and(|cut| idx >= cut) { self.overflow_advance } else { 0.0 }
    }

    pub fn row(&self, theme: &CapyTheme, idx: usize, has_icon: bool, has_reset: bool) -> SettingsBarPopoverRow {
        Self::columns(theme, Rect::new(self.list.x, self.row_y(idx), self.list.width, self.row_height), has_icon, has_reset)
    }

    fn columns(theme: &CapyTheme, row: Rect, has_icon: bool, has_reset: bool) -> SettingsBarPopoverRow {
        let m = &theme.metrics;
        let (gap, h) = (m.spacing.sm, m.control_height.min(row.height));
        let cy = row.y + (row.height - h) * 0.5;
        let eye = Rect::new(row.x, cy, m.form.eye_width, h);
        let grip = Rect::new(row.max_x() - m.form.grip_width, cy, m.form.grip_width, h);
        let action_x = eye.max_x().min(grip.x);
        let action = Rect::new(action_x, row.y + 1.0, (grip.x - m.spacing.xs - action_x).max(0.0), (row.height - 2.0).max(h));
        let control_w = (146.0_f32).min((row.width * 0.44).max(96.0));
        let control = Rect::new((grip.x - gap - control_w).max(eye.max_x() + gap), cy, control_w, h);
        let mut lx = eye.max_x() + gap;
        let icon = if has_icon { let r = Rect::new(lx, row.y + (row.height - m.icon.md) * 0.5, m.icon.md, m.icon.md); lx = r.max_x() + gap; r } else { Rect::ZERO };
        let lh = m.typography.body.line_height.min(row.height);
        let label_y = row.y + (row.height - lh) * 0.5;
        let label_span = Rect::new(lx, label_y, (control.x - lx).max(0.0), lh);
        let reserve = if has_reset { reset_dot_reserve(theme) } else { 0.0 };
        let label = Rect::new(lx, label_y, (control.x - m.spacing.md - lx - reserve).max(0.0), lh);
        SettingsBarPopoverRow { row, eye, action, icon, label, label_span, control, grip }
    }

    fn row_foreground(theme: &CapyTheme, dragged: bool, enabled: bool) -> ctk_scene::Color {
        let base = if dragged { theme.palette.text.with_alpha(theme.metrics.form.drag_source_opacity) } else { theme.palette.text };
        if enabled { base } else { base.with_alpha(base.0[3] * theme.metrics.form.disabled_opacity) }
    }

    pub fn paint_row_decoration<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: &SettingsBarPopoverRow, item: SettingsBarRowDecoration<'_>) {
        super::form::paint_eye_toggle(ctx, theme, row.eye, item.visible, true, item.eye_state);
        let fg = Self::row_foreground(theme, item.dragged, item.enabled);
        if let Some(icon) = item.icon && !row.icon.is_empty() { ctx.declare(row.icon).icon(icon, fg, Some(theme.metrics.icon.md)).finish(); }
        if !row.label.is_empty() { paint_text_styled(ctx, row.label, item.label, theme.metrics.typography.body, fg, TextAlign::Start, Some(1)); }
        super::form::paint_reorder_grip(ctx, theme, row.grip);
    }

    pub fn paint_command_row<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: &SettingsBarPopoverRow, item: SettingsBarCommandRow<'_>) {
        super::form::paint_eye_toggle(ctx, theme, row.eye, item.visible, true, item.eye_state);
        let m = &theme.metrics;
        let state = item.action_state.with(Interaction::DISABLED, !item.enabled);
        let menu = theme.menu_style(crate::CapyMenu::Button, ctx.tone, state);
        let fill = if state.is_selected() { menu.chosen_fill } else { menu.item_fill };
        let focus = theme.focus_ring(state);
        if fill.0[3] > 0.0 || focus.is_some() {
            ctx.declare(row.action).radius(m.radius.control).fill(fill).focus_ring(focus).finish();
        }
        let fg = Self::row_foreground(theme, item.dragged, item.enabled);
        if let Some(icon) = item.icon && !row.icon.is_empty() {
            ctx.declare(row.icon).icon(icon, fg, Some(m.icon.md)).finish();
        }
        let mut right = row.action.max_x() - m.spacing.sm;
        let aux = theme.palette.secondary_text.with_alpha(
            theme.palette.secondary_text.0[3] * if item.enabled { 1.0 } else { m.form.disabled_opacity },
        );
        if item.has_submenu {
            let chev = m.icon.chevron;
            let x = (right - chev).max(row.label.x);
            ctx.declare(Rect::new(x, row.action.y + (row.action.height - chev) * 0.5, chev, chev))
                .icon(m.icons.submenu_arrow, aux, Some(chev)).finish();
            right = (x - m.spacing.sm).max(row.label.x);
        } else if let Some(shortcut) = item.shortcut.filter(|s| !s.is_empty()) {
            let style = m.typography.caption;
            let sw = ctx.measure_text(shortcut, style, None).width.ceil().min((right - row.label.x).max(0.0));
            if sw > 0.0 {
                let sy = row.action.y + (row.action.height - style.line_height) * 0.5;
                paint_text_styled(ctx, Rect::new(right - sw, sy, sw, style.line_height), shortcut, style, aux, TextAlign::End, Some(1));
                right = (right - sw - m.spacing.md).max(row.label.x);
            }
        }
        let label_r = Rect::new(row.label.x, row.label.y, (right - row.label.x).max(0.0), row.label.height);
        if !label_r.is_empty() {
            paint_text_styled(ctx, label_r, item.label, m.typography.body, fg, TextAlign::Start, Some(1));
        }
        super::form::paint_reorder_grip(ctx, theme, row.grip);
    }

    pub fn paint_divider_row<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, row: &SettingsBarPopoverRow, dragged: bool, remove_state: Interaction, fresh: Option<(u64, u64)>,
    ) {
        let m = &theme.metrics;
        let fresh_dur = m.motion.emphasized * 6;
        if let Some((key, started_ns)) = fresh && !ctx.reduced_motion() && ctx.now_ns().saturating_sub(started_ns) < fresh_dur.as_nanos() as u64 {
            let tr = ctk::Transition::new(ctk::AnimProp::Opacity, m.motion.ease_out, fresh_dur);
            let effect = ctx.alloc_effect(1.0);
            ctx.declare_opacity(ctk::DeclaredOpacity { key, effect, from: 1.0, to: 0.0, damage: row.row, transition: tr, started_ns });
            ctx.with_effect(effect, |ctx| {
                ctx.declare(row.row).radii(ctk_scene::Radii::uniform(m.radius.control)).fill(theme.palette.selection).finish();
            });
        }
        let text = theme.palette.text;
        let ink = if remove_state.is_hovered() || remove_state.is_pressed() { text } else { text.with_alpha(text.0[3] * m.form.toggle_fade[0]) };
        ctx.declare(row.eye).radii(ctk_scene::Radii::uniform(m.radius.control))
            .fill(theme.state_tint(ctk_scene::Color::TRANSPARENT, remove_state, 0.08, 0.16))
            .focus_ring(theme.focus_ring(remove_state)).finish();
        let size = m.icon.md;
        ctx.declare(Rect::new(row.eye.x + (row.eye.width - size) * 0.5, row.eye.y + (row.eye.height - size) * 0.5, size, size))
            .icon("layer-close-symbolic", ink, Some(size)).finish();
        let (lx, lw) = (row.action.x + m.spacing.xs, (row.action.max_x() - m.spacing.xs - (row.action.x + m.spacing.xs)).max(0.0));
        if lw > 0.0 {
            let base = theme.palette.secondary_text;
            let color = if dragged { base.with_alpha(base.0[3] * m.form.drag_source_opacity) } else { base };
            ctx.declare(Rect::new(lx, (row.row.y + (row.row.height - 1.5) * 0.5).round(), lw, 1.5)).fill(color).finish();
        }
        super::form::paint_reorder_grip(ctx, theme, row.grip);
    }

    pub fn paint_back_header<T, O>(
        ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, c: Rect, header: SettingsBarHeader, pad_x: f32, title: &str, back_state: Interaction,
    ) -> (Rect, Rect) {
        let (m, icon) = (&theme.metrics, theme.metrics.icon.md);
        let back_x = (c.x + header.title_inset - m.spacing.xs).max(c.x + pad_x);
        let back = Rect::new(back_x, c.y + header.top + (header.height - m.control_height) * 0.5, (c.max_x() - pad_x - back_x).max(0.0), m.control_height);
        ctx.declare(back).radius(m.radius.control)
            .fill(theme.state_tint(ctk_scene::Color::TRANSPARENT, back_state, 0.08, 0.16))
            .focus_ring(theme.focus_ring(back_state)).finish();
        ctx.declare(Rect::new(back.x + m.spacing.xs, back.y + (back.height - icon) * 0.5, icon, icon))
            .icon(m.icons.submenu_back, theme.palette.text, Some(icon)).finish();
        let (tx, lh) = (back.x + m.spacing.xs + icon + m.spacing.sm, header.title.line_height);
        paint_text_styled(ctx, Rect::new(tx, c.y + header.top + (header.height - lh) * 0.5, (back.max_x() - tx).max(0.0), lh),
            title, header.title, theme.palette.text, TextAlign::Start, Some(1));
        let body_y = c.y + header.total();
        (back, Rect::new(c.x + pad_x, body_y, (c.width - pad_x * 2.0).max(0.0), (c.max_y() - body_y).max(0.0)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint_drag_feedback<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, from_idx: usize, to_idx: usize, offset: [f32; 2], scroll_y: f32, label: &str) {
        let gap = match self.overflow_at {
            Some(cut) if to_idx > cut || (to_idx == cut && from_idx >= cut) => self.overflow_advance,
            _ => 0.0,
        };
        let insert_y = (self.list.y + to_idx as f32 * self.pitch + gap - scroll_y).clamp(self.list.y, self.list.max_y());
        let ghost = self.row(theme, from_idx, false, false).row.translate(offset[0], offset[1] - scroll_y);
        super::form::paint_reorder_feedback(ctx, theme, self.list, insert_y, ghost, label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components::capture;
    use ctk_scene::DrawCmd;
    use layer_ui::PhoneSheetScale;

    #[test]
    fn the_phone_drawer_title_matches_the_other_drawers_and_keeps_its_room() {
        let base = CapyTheme::light_default();
        let theme = base.for_phone_sheet_scale(PhoneSheetScale::Plain);
        let brushes = base.for_phone_sheet_scale(PhoneSheetScale::List).metrics.drawer;
        let c = Rect::new(8.0, 446.0, 374.0, 390.0);
        let paint = |title: &str| {
            let edit = SettingsBarEditAction { icon: Some("gear-symbolic"), label: "Edit Brush…", changed: false };
            let options = SettingsBarPopoverOptions { edit: Some(edit), ..Default::default() };
            let (popup, cmds) = capture([390.0, 844.0], |ctx| {
                let pad = theme.metrics.drawer.padding;
                SettingsBarPopover::paint_in(ctx, &theme, c, SettingsBarHeader::drawer(&theme.metrics), [pad, pad, 0.0], title, "Reset", 3, options)
            });
            let run = cmds.into_iter().find_map(|cmd| match cmd { DrawCmd::TextRun(run) if run.text.as_ref() == title => Some(run), _ => None }).unwrap();
            (popup, run)
        };
        let (short, run) = paint("Pencil");
        assert_eq!((run.font_size, run.font_weight), (brushes.title.size, brushes.title.weight));
        assert_eq!(run.rect.x, c.x + brushes.title_inset(false));
        assert!((run.rect.y + run.rect.height * 0.5 - (c.y + brushes.header_height * 0.5)).abs() <= 0.5);
        assert_eq!(short.list.y, c.y + brushes.header_height);

        let (long, run) = paint("Round Watercolor");
        let needed = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new("Round Watercolor", brushes.title.into()))).width;
        assert!(run.rect.width >= needed, "the whole name is shown: {} of {needed}", run.rect.width);
        assert!(long.edit.unwrap().width < short.edit.unwrap().width);
        assert_eq!(long.edit.unwrap().max_x(), short.edit.unwrap().max_x());
    }

    #[test]
    fn layout_caps_keep_clear_at_half_room_or_six_rows_and_leaves_ordinary_natural() {
        let theme = CapyTheme::dark_default();
        let usable = Rect::new(0.0, 48.0, 1280.0, 740.0);
        let bottom_opener = Rect::new(600.0, 736.0, 36.0, 36.0);
        let top_opener = Rect::new(600.0, 60.0, 36.0, 36.0);
        let six = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), SettingsBarPopover::PAD_Y, 6, SettingsBarPopoverOptions::default());

        let ordinary = SettingsBarPopoverOptions::default();
        let keep_clear = SettingsBarPopoverOptions { keep_clear: Some(usable), ..ordinary };

        let natural_10 = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), SettingsBarPopover::PAD_Y, 10, ordinary);
        assert_eq!(SettingsBarPopover::layout(&theme, bottom_opener, usable, 10, ordinary).height, natural_10);

        let mid_vp = Rect::new(0.0, 0.0, 1400.0, 900.0);
        let center_opener = Rect::new(680.0, 400.0, 36.0, 36.0);
        let larger_side = (center_opener.y - mid_vp.y).max(mid_vp.max_y() - center_opener.max_y());
        let tall = SettingsBarPopover::layout(&theme, center_opener, mid_vp, 34, ordinary);
        assert!(tall.height <= larger_side, "tall list fits on larger side: {} vs {}", tall.height, larger_side);
        let (tall_popup, _) = capture([1400.0, 900.0], |ctx| {
            SettingsBarPopover::paint(ctx, &theme, center_opener, mid_vp, "Selection", "Reset", 34, ordinary)
        });
        assert!(tall_popup.outline.rect.intersect(center_opener).is_empty(), "tall list does not cover opener: {:?} vs {:?}", tall_popup.outline.rect, center_opener);
        assert_eq!(SettingsBarPopover::layout(&theme, center_opener, mid_vp, 6, ordinary).height, six);

        let natural_20 = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), SettingsBarPopover::PAD_Y, 20, ordinary);

        let full_vp = Rect::new(0.0, 0.0, 1280.0, 820.0);
        let bottom_size = SettingsBarPopover::layout(&theme, bottom_opener, full_vp, 20, keep_clear);
        let top_size = SettingsBarPopover::layout(&theme, top_opener, full_vp, 20, keep_clear);
        assert!(bottom_size.height < natural_20 && bottom_size.height >= six);
        assert!(top_size.height < natural_20 && top_size.height >= six);
        assert!((bottom_size.height - top_size.height).abs() <= 4.0);

        let short_natural = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), SettingsBarPopover::PAD_Y, 3, keep_clear);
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

    #[test]
    fn overflow_line_places_between_rows_and_drag_skips_it() {
        let theme = CapyTheme::light_default();
        let vp = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let opener = Rect::new(500.0, 740.0, 36.0, 36.0);
        let plain = SettingsBarPopoverOptions::default();
        let with_line = SettingsBarPopoverOptions { overflow_at: Some(2), ..plain };
        let (popup, cmds) = capture([1280.0, 800.0], |ctx| {
            let p = SettingsBarPopover::paint(ctx, &theme, opener, vp, "Pencil", "Reset", 5, with_line);
            p.paint_overflow_line(ctx, &theme, "Bar is full");
            p
        });
        let r1 = popup.row(&theme, 1, true, false).row;
        let r2 = popup.row(&theme, 2, true, false).row;
        let line = popup.overflow_line_rect().expect("overflow line rect");
        assert!(line.y > r1.max_y() && line.max_y() < r2.y, "line {line:?} sits between row 1 {r1:?} and row 2 {r2:?}");
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Bar is full")));
        let h_plain = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), SettingsBarPopover::PAD_Y, 5, plain);
        let h_line = SettingsBarPopover::natural_height(&theme.metrics, SettingsBarHeader::popover(&theme.metrics), SettingsBarPopover::PAD_Y, 5, with_line);
        assert!((h_line - h_plain - popup.overflow_gap().unwrap().1).abs() < 0.01);

        let geo = crate::components::form::OrderedListGeometry {
            origin_y: popup.list.y,
            first: 0,
            pitch: popup.pitch,
            count: 5,
            midpoint_after: true,
            gap: popup.overflow_gap(),
        };
        let r3 = popup.row(&theme, 3, true, false).row;
        let mut scroll = ctk::ScrollView::new(ctk::ScrollAreaKey(1));
        let down = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Down, [r3.x + 10.0, r3.y + r3.height * 0.5], [1280.0, 800.0], 1);
        let mut drag = crate::components::form::OrderedListDrag::pickup(3, &down, r3, geo);
        let over_line = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Move, [r3.x + 10.0, line.y + line.height * 0.5], [1280.0, 800.0], 2);
        let _ = drag.track::<()>( &over_line, &mut scroll);
        assert_eq!(drag.state().to, 2);
        let over_r1 = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Move, [r3.x + 10.0, r1.y + 4.0], [1280.0, 800.0], 3);
        let _ = drag.track::<()>( &over_r1, &mut scroll);
        assert_eq!(drag.state().to, 1);
        let over_r4 = ctk::PointerEvent::mouse(ctk::MouseButton::Primary, ctk::PointerPhase::Move, [r3.x + 10.0, popup.row(&theme, 4, true, false).row.max_y() - 2.0], [1280.0, 800.0], 4);
        let _ = drag.track::<()>( &over_r4, &mut scroll);
        assert_eq!(drag.state().to, 5);
    }

    #[test]
    fn command_row_paints_icon_once_and_highlights_on_hover_in_light_and_dark() {
        let vp = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let opener = Rect::new(500.0, 740.0, 36.0, 36.0);
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            let paint_row = |action_state: Interaction, enabled: bool| {
                capture([1280.0, 800.0], |ctx| {
                    let p = SettingsBarPopover::paint(ctx, &theme, opener, vp, "Pencil", "Reset", 2, SettingsBarPopoverOptions::default());
                    let r = p.row(&theme, 0, true, false);
                    SettingsBarPopover::paint_command_row(ctx, &theme, &r, SettingsBarCommandRow {
                        icon: Some("reset"),
                        label: "Reset Brush",
                        shortcut: Some("Ctrl+T"),
                        has_submenu: false,
                        visible: false,
                        dragged: false,
                        enabled,
                        eye_state: Interaction::NONE,
                        action_state,
                    });
                    r
                })
            };
            let (row, idle_cmds) = paint_row(Interaction::NONE, true);
            assert!(row.action.contains([row.icon.x + 2.0, row.icon.y + 2.0]));
            assert!(row.action.contains([row.label.x + 20.0, row.label.y + 2.0]));
            assert!(row.action.max_x() < row.grip.x && row.action.x >= row.eye.max_x());
            assert!((row.icon.x - row.action.x - theme.metrics.spacing.sm).abs() < 0.01);
            assert!((row.icon.x - (row.eye.max_x() + theme.metrics.spacing.sm)).abs() < 0.01);
            assert!((row.label.x - (row.icon.max_x() + theme.metrics.spacing.sm)).abs() < 0.01);
            let icon_count = idle_cmds.iter().filter(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "reset")).count();
            assert_eq!(icon_count, 1, "command icon appears once, not twice");
            let hover_fill = theme.menu_style(crate::CapyMenu::Button, ctk::SurfaceTone::Opaque, Interaction::HOVER).item_fill;
            assert!(!idle_cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == hover_fill.0)));

            let (_, hover_cmds) = paint_row(Interaction::HOVER, true);
            assert!(hover_cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect, fill, .. } if *rect == row.action && *fill == hover_fill.0)));

            let (_, disabled_cmds) = paint_row(Interaction::HOVER, false);
            assert!(!disabled_cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == hover_fill.0)));
            assert!(idle_cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Ctrl+T")));

            let ((popup, back_r), extra_cmds) = capture([1280.0, 800.0], |ctx| {
                let p = SettingsBarPopover::paint(ctx, &theme, opener, vp, "Selection", "Reset", 2, SettingsBarPopoverOptions {
                    secondary_action: Some("Add Divider"), ..Default::default()
                });
                let r0 = p.row(&theme, 0, true, false);
                SettingsBarPopover::paint_command_row(ctx, &theme, &r0, SettingsBarCommandRow {
                    icon: Some("mask"), label: "Mask", shortcut: None, has_submenu: true, visible: true,
                    dragged: false, enabled: true, eye_state: Interaction::NONE, action_state: Interaction::NONE,
                });
                let r1 = p.row(&theme, 1, false, false);
                SettingsBarPopover::paint_divider_row(ctx, &theme, &r1, false, Interaction::NONE, Some((7, 0)));
                let (back, _) = SettingsBarPopover::paint_back_header(ctx, &theme, Rect::new(0., 0., 360., 400.), SettingsBarHeader::drawer(&theme.metrics), 12., "Filter", Interaction::NONE);
                (p, back)
            });
            assert!(popup.secondary.is_some_and(|s| s.max_x() < popup.reset.x));
            assert!(back_r.width > 0.0);
            assert!(extra_cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == theme.palette.selection.0)));
            for icon in [theme.metrics.icons.submenu_arrow, "layer-close-symbolic", theme.metrics.icons.submenu_back] {
                assert!(extra_cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon: id, .. } if id.as_str() == icon)), "missing {icon}");
            }
        }
    }

    #[test]
    fn hidden_rows_keep_full_name_and_icon_color_while_fading_only_the_eye() {
        let vp = Rect::new(0.0, 0.0, 1280.0, 800.0);
        let opener = Rect::new(500.0, 740.0, 36.0, 36.0);
        let colors = |cmds: &[DrawCmd]| {
            let label = cmds.iter().find_map(|c| match c {
                DrawCmd::TextRun(run) if run.text.as_ref() == "Grow" => Some(run.color),
                _ => None,
            }).expect("row label");
            let icon = cmds.iter().find_map(|c| match c {
                DrawCmd::Icon { icon, tint, .. } if icon.as_str() == "selection-grow" => Some(*tint),
                _ => None,
            }).expect("row icon");
            let eye = cmds.iter().find_map(|c| match c {
                DrawCmd::Icon { icon, tint, .. } if icon.as_str() == "layer-eye-symbolic" || icon.as_str() == "layer-eye-hidden-symbolic" => Some(*tint),
                _ => None,
            }).expect("eye icon");
            (label, icon, eye)
        };
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            for command in [false, true] {
                let paint = |visible: bool, enabled: bool| {
                    let (_, cmds) = capture([1280.0, 800.0], |ctx| {
                        let p = SettingsBarPopover::paint(ctx, &theme, opener, vp, "Selection", "Reset", 1, SettingsBarPopoverOptions::default());
                        let r = p.row(&theme, 0, true, false);
                        if command {
                            SettingsBarPopover::paint_command_row(ctx, &theme, &r, SettingsBarCommandRow {
                                icon: Some("selection-grow"), label: "Grow", shortcut: None, has_submenu: false,
                                visible, dragged: false, enabled, eye_state: Interaction::NONE, action_state: Interaction::NONE,
                            });
                        } else {
                            SettingsBarPopover::paint_row_decoration(ctx, &theme, &r, SettingsBarRowDecoration {
                                icon: Some("selection-grow"), label: "Grow", visible, dragged: false, enabled, eye_state: Interaction::NONE,
                            });
                        }
                    });
                    colors(&cmds)
                };
                let (shown_lbl, shown_ic, shown_eye) = paint(true, true);
                let (hidden_lbl, hidden_ic, hidden_eye) = paint(false, true);
                let (shown_dis_lbl, shown_dis_ic, _) = paint(true, false);
                let (hidden_dis_lbl, hidden_dis_ic, _) = paint(false, false);
                assert_eq!(hidden_lbl, shown_lbl, "hidden enabled label matches shown (command={command})");
                assert_eq!(hidden_ic, shown_ic, "hidden enabled icon matches shown (command={command})");
                assert_eq!(hidden_lbl, theme.palette.text.0);
                assert_eq!(hidden_dis_lbl, shown_dis_lbl, "hidden disabled label matches shown disabled (command={command})");
                assert_eq!(hidden_dis_ic, shown_dis_ic, "hidden disabled icon matches shown disabled (command={command})");
                assert!(hidden_dis_lbl[3] < hidden_lbl[3], "disabled label stays fainter (command={command})");
                assert!(hidden_dis_ic[3] < hidden_ic[3], "disabled icon stays fainter (command={command})");
                assert!(hidden_eye[3] < shown_eye[3], "hidden eye stays fainter than shown eye (command={command})");
            }
        }
    }
}
