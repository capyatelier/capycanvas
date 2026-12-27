use std::hash::Hash;

use ctk::layout::place;
use ctk::{Button, Interaction, PaintCtx};
use ctk_scene::{Rect, TextAlign, TextTruncate};

use crate::components::controls::paint_row_chevron;
use crate::components::layer_row::paint_layer_drag_ghost;
use crate::metrics::brush_library as bl;
use crate::{CapyButton, CapyTheme};

pub struct SingleColumnPickerLayout {
    pub row_y: Vec<f32>,
    pub row_height: f32,
    pub content_height: f32,
}

impl SingleColumnPickerLayout {
    pub fn compute(rows: &[layer_ui::DrawerPickerRow], m: &crate::CapyMetrics) -> Self {
        let pad = m.drawer.padding;
        let row_h = m.drawer.set_row_height;
        let row_gap = m.drawer.set_row_gap;
        let section_gap = (row_h * 0.5).round();
        let mut row_y = Vec::with_capacity(rows.len());
        let mut y = pad;
        for (i, row) in rows.iter().enumerate() {
            if i > 0 {
                y += if row.section != rows[i - 1].section { section_gap } else { row_gap };
            }
            row_y.push(y);
            y += row_h;
        }
        let content_height = if rows.is_empty() { pad * 2.0 } else { y + pad };
        Self { row_y, row_height: row_h, content_height }
    }
}

pub fn picker_drawer_height(rows: &[layer_ui::DrawerPickerRow], m: &crate::CapyMetrics) -> f32 {
    super::header::overlays::brush_header_height_for(m) + SingleColumnPickerLayout::compute(rows, m).content_height
}

pub fn fill_and_shape_sheet_height(view: &layer_ui::DrawerPickerView, width: f32, m: &crate::CapyMetrics) -> f32 {
    let side_w = (width * LibraryPhoneLayout::SIDEBAR_FRACTION)
        .clamp(LibraryPhoneLayout::SIDEBAR_MIN, LibraryPhoneLayout::SIDEBAR_MAX)
        .round()
        .min(width.max(0.0));
    let main_w = (width - side_w).max(0.0);
    let pad = m.drawer.padding;
    let row_w = (main_w - pad * 2.0).max(0.0);
    let row_h = super::controls::brush_library_row_height_for(m, row_w);
    let max_rows = view.sets.iter().map(|s| s.count).max().unwrap_or(view.rows.len());
    let list_h = if max_rows == 0 {
        pad * 2.0
    } else {
        pad * 2.0 + max_rows as f32 * row_h + max_rows.saturating_sub(1) as f32 * m.drawer.brush_row_gap
    };
    let sets_h = if view.sets.is_empty() {
        pad * 2.0
    } else {
        pad * 2.0 + view.sets.len() as f32 * m.drawer.set_row_height + view.sets.len().saturating_sub(1) as f32 * m.drawer.set_row_gap
    };
    super::header::overlays::brush_header_height_for(m) + list_h.max(sets_h)
}

pub fn default_row_width() -> f32 {
    280.0
}

pub fn default_set_width() -> f32 {
    160.0
}

pub struct LibraryDesktopLayout {
    pub sidebar: Rect,
    pub sets_viewport: Rect,
    pub main: Rect,
}

impl LibraryDesktopLayout {
    pub fn compute(rect: Rect, theme: &CapyTheme) -> Self {
        let side_w = theme.metrics.drawer.sidebar_width.min((rect.width * 0.42).max(120.0));
        let sidebar = Rect::new(rect.x, rect.y, side_w, rect.height);
        let main = Rect::new(sidebar.max_x(), rect.y, (rect.width - side_w).max(0.0), rect.height);
        Self { sidebar, sets_viewport: sidebar, main }
    }
}

pub struct LibraryPhoneLayout;

impl LibraryPhoneLayout {
    pub const SIDEBAR_FRACTION: f32 = 0.40;
    pub const SIDEBAR_MIN: f32 = 120.0;
    pub const SIDEBAR_MAX: f32 = 156.0;

    pub fn compute(rect: Rect, _theme: &CapyTheme) -> LibraryDesktopLayout {
        let side_w = (rect.width * Self::SIDEBAR_FRACTION)
            .clamp(Self::SIDEBAR_MIN, Self::SIDEBAR_MAX)
            .round()
            .min(rect.width.max(0.0));
        let sidebar = Rect::new(rect.x, rect.y, side_w, rect.height);
        let main = Rect::new(sidebar.max_x(), rect.y, (rect.width - side_w).max(0.0), rect.height);
        LibraryDesktopLayout { sidebar, sets_viewport: sidebar, main }
    }
}

pub struct LibraryNarrowLayout {
    pub strip_viewport: Rect,
    pub main: Rect,
}

impl LibraryNarrowLayout {
    pub fn compute(rect: Rect, theme: &CapyTheme) -> Self {
        let pad = theme.metrics.drawer.padding;
        let strip_viewport = Rect::new(
            rect.x + pad,
            rect.y + pad,
            (rect.width - pad * 2.0).max(0.0),
            theme.metrics.drawer.chip_strip_height,
        );
        let main_y = strip_viewport.max_y() + theme.metrics.spacing.sm;
        let main = Rect::new(rect.x, main_y, rect.width, (rect.max_y() - main_y).max(0.0));
        Self { strip_viewport, main }
    }
}

pub struct LibraryMainLayout {
    pub rename_bar: Option<Rect>,
    pub divider: Option<Rect>,
    pub list_viewport: Rect,
}

impl LibraryMainLayout {
    pub fn compute(rect: Rect, theme: &CapyTheme, show_rename_bar: bool) -> Self {
        let mut y = rect.y;
        let (rename_bar, divider) = if show_rename_bar {
            let bar_h = theme.metrics.control_height + theme.metrics.spacing.sm * 2.0;
            let bar = Rect::new(rect.x, y, rect.width, bar_h);
            let div = Rect::new(rect.x, bar.max_y(), rect.width, 1.0);
            y = div.max_y();
            (Some(bar), Some(div))
        } else {
            (None, None)
        };
        let list_viewport = Rect::new(rect.x, y, rect.width, (rect.max_y() - y).max(0.0));
        Self { rename_bar, divider, list_viewport }
    }

    pub fn paint_divider<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        if let Some(divider) = self.divider {
            out.declare(divider).fill(theme.palette.sidebar_border).finish();
        }
    }
}

pub fn narrow_chip_width<T, O>(out: &PaintCtx<'_, T, O>, theme: &CapyTheme, label: &str) -> f32 {
    let dr = &theme.metrics.drawer;
    (out.measure_text(label, theme.metrics.typography.body, None).width.ceil() + dr.chip_pad_x * 2.0)
        .max(56.0_f32.max(dr.chip_strip_height))
}

pub struct LibraryEmptyLayout {
    pub text_rect: Rect,
}

impl LibraryEmptyLayout {
    pub fn compute<T, O>(
        out: &PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        vp: Rect,
        message: &str,
    ) -> Self {
        let m = &theme.metrics;
        let max_w = (vp.width - m.spacing.xl * 2.0).max(80.0);
        let text_h = out.measure_text(message, m.typography.body, Some(max_w)).height.ceil();
        let start_y = vp.y + ((vp.height - text_h) * 0.42).max(m.spacing.xl);
        let text_rect = Rect::new(vp.x + m.spacing.xl, start_y, max_w, text_h);
        Self { text_rect }
    }

    pub fn paint_message<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, message: &str) {
        out.declare(self.text_rect)
            .text(message, theme.metrics.typography.body, theme.palette.secondary_text, TextAlign::Center)
            .max_lines(None)
            .finish();
    }
}

pub fn paint_library_button<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    key: impl Hash,
    rect: Rect,
    label: Option<&str>,
    icon: Option<&'static str>,
    state: Interaction,
) {
    out.press_surface(("library-button", key), rect, state, theme.press(), |out, state| {
        let mut button = Button::new(CapyButton::Chip, rect).state(state);
        if let Some(label) = label { button = button.label(label); }
        if let Some(icon) = icon { button = button.icon(icon); }
        button.paint(out, theme);
    });
}

pub fn library_set_rename_field_rect(theme: &CapyTheme, row: Rect) -> Rect {
    let m = &theme.metrics;
    let pad = m.drawer.padding;
    let field_h = m.control_height.min((row.height - 4.0).max(20.0));
    let x = row.x + pad + m.icon.md + m.spacing.sm;
    let w = (row.max_x() - pad - x).max(40.0);
    Rect::new(x, row.y + (row.height - field_h) * 0.5, w, field_h)
}

pub fn library_narrow_rename_field_rect(theme: &CapyTheme, bar: Rect) -> Rect {
    let m = &theme.metrics;
    let pad = m.drawer.padding;
    let field_h = m.control_height.min((bar.height - 4.0).max(20.0));
    Rect::new(bar.x + pad, bar.y + (bar.height - field_h) * 0.5, (bar.width - pad * 2.0).max(40.0), field_h)
}

#[derive(Clone, Copy)]
pub enum RowTrailing<'a> {
    None,
    Count(&'a str),
    Chevron(Interaction),
}

#[allow(clippy::too_many_arguments)]
pub fn paint_library_set_row<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    key: impl Hash,
    rect: Rect,
    icon: &'static str,
    label: &str,
    trailing: RowTrailing<'_>,
    state: Interaction,
    lifted: bool,
    accent_ring: bool,
    drop_target: bool,
) -> Option<Rect> {
    let press_state = state.with(Interaction::DISABLED, state.is_disabled() || lifted || drop_target);
    out.press_surface(("library-set-row", key), rect, press_state, theme.press(), |out, effective| {
        let state = state.with(Interaction::PRESSED, effective.is_pressed());
        let (m, c) = (&theme.metrics, &theme.palette);
        let pad = m.drawer.padding;
        Button::new(CapyButton::ListRow, rect).state(state).paint(out, theme);
        if accent_ring {
            let width = if drop_target { m.border.emphasis } else { m.border.selected };
            out.declare(rect).radius(m.drawer.row_radius).border(ctk::Border::new(c.accent, width)).finish();
        }
        let fg = if state.contains(Interaction::DISABLED) { c.text.with_alpha(0.45) } else if lifted { c.secondary_text.with_alpha(0.6) } else { c.text };
        let icon_r = place(rect, ctk::layout::Span::start(pad, m.icon.md), ctk::layout::Span::Center { size: m.icon.md });
        out.declare(icon_r).icon(icon, fg, None).finish();
        let lh = m.typography.body.line_height;
        let mut right = rect.max_x() - pad;
        let mut chevron = None;
        match trailing {
            RowTrailing::None => {}
            RowTrailing::Count(text) => {
                let cw = out.measure_text(text, m.typography.caption, None).width.ceil().max(12.0);
                let cr = Rect::new(right - cw, rect.y + (rect.height - m.typography.caption.line_height) * 0.5, cw, m.typography.caption.line_height);
                out.declare(cr).text(text, m.typography.caption, c.secondary_text, TextAlign::End).max_lines(Some(1)).finish();
                right = cr.x - m.spacing.sm;
            }
            RowTrailing::Chevron(state) => {
                let r = paint_row_chevron(out, theme, rect, lh, state);
                chevron = Some(r);
                right = r.x - m.spacing.xs;
            }
        }
        let tx = icon_r.max_x() + m.spacing.sm;
        let label_r = Rect::new(tx, rect.y + (rect.height - lh) * 0.5, (right - tx).max(8.0), lh);
        out.declare(label_r)
            .text(label, m.typography.body, fg, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
        chevron
    })
}

pub fn paint_library_error_pill<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    anchor: Rect,
    text: &str,
    max_w: f32,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    let w = max_w.clamp(160.0, 300.0);
    let measured = out.measure_text(text, m.typography.caption, Some(w - 16.0));
    let pill_w = (measured.width.ceil() + 16.0).clamp(40.0, w);
    let pill_h = measured.height.ceil() + 8.0;
    let pill = Rect::new(anchor.x, anchor.max_y() + 4.0, pill_w, pill_h);
    out.declare(pill)
        .radius(m.radius.control)
        .fill(c.destructive.with_alpha(0.18))
        .border(ctk::Border::new(c.destructive, m.border.standard))
        .finish();
    out.declare(Rect::new(pill.x + 8.0, pill.y + 4.0, (pill.width - 16.0).max(0.0), (pill.height - 8.0).max(0.0)))
        .text(text, m.typography.caption, c.destructive, TextAlign::Start)
        .max_lines(None)
        .finish();
}

pub fn paint_library_drag_overlay<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    pos: [f32; 2],
    label: &str,
) {
    let ghost = Rect::new(pos[0] + 10.0, pos[1] - 14.0, bl::DRAG_GHOST_WIDTH, 32.0);
    paint_layer_drag_ghost(out, theme, ghost, label);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_library_layout_uses_compact_two_columns_without_changing_desktop() {
        let theme = CapyTheme::dark_default();
        for (width, expected_side, expected_main) in [
            (304.0_f32, 122.0_f32, 182.0_f32),
            (374.0_f32, 150.0_f32, 224.0_f32),
            (450.0_f32, 156.0_f32, 294.0_f32),
            (240.0_f32, 120.0_f32, 120.0_f32),
        ] {
            let rect = Rect::new(8.0, 20.0, width, 360.0);
            let phone = LibraryPhoneLayout::compute(rect, &theme);
            assert_eq!(phone.sidebar, Rect::new(8.0, 20.0, expected_side, 360.0));
            assert_eq!(phone.sets_viewport, phone.sidebar);
            assert_eq!(phone.main, Rect::new(8.0 + expected_side, 20.0, expected_main, 360.0));
        }

        let desktop_rect = Rect::new(0.0, 0.0, 600.0, 480.0);
        let desktop = LibraryDesktopLayout::compute(desktop_rect, &theme);
        let expected_desktop_side = theme.metrics.drawer.sidebar_width.min((600.0_f32 * 0.42).max(120.0));
        assert_eq!(desktop.sidebar.width, expected_desktop_side);
        assert_eq!(desktop.main.width, 600.0 - expected_desktop_side);
    }
}
