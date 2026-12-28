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

pub fn library_set_start_height(start: &layer_ui::DrawerPickerSetStart, m: &crate::CapyMetrics) -> f32 {
    match start {
        layer_ui::DrawerPickerSetStart::Joined => 0.0,
        layer_ui::DrawerPickerSetStart::Line => bl::SET_LINE_GAP * 2.0 + 1.0,
        layer_ui::DrawerPickerSetStart::Caption { .. } => bl::SET_LINE_GAP + m.typography.caption.line_height + m.spacing.xs,
    }
}

pub fn paint_library_set_start<T, O>(out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, start: &layer_ui::DrawerPickerSetStart, row: Rect, inset: f32) {
    let width = (row.width - inset * 2.0).max(0.0);
    match start {
        layer_ui::DrawerPickerSetStart::Joined => {}
        layer_ui::DrawerPickerSetStart::Line => {
            out.declare(Rect::new(row.x + inset, row.y - bl::SET_LINE_GAP - 1.0, width, 1.0)).fill(theme.palette.sidebar_border).finish();
        }
        layer_ui::DrawerPickerSetStart::Caption { text } => {
            let style = theme.metrics.typography.caption;
            out.declare(Rect::new(row.x + inset, row.y - theme.metrics.spacing.xs - style.line_height, width, style.line_height))
                .text(&**text, style, theme.palette.secondary_text, TextAlign::Start).max_lines(Some(1)).finish();
        }
    }
}

pub fn paint_library_note<T, O>(out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, vp: Rect, width: f32, note: &str) -> Rect {
    let (style, pad, width) = (theme.metrics.typography.caption, theme.metrics.drawer.padding, width.max(1.0));
    let height = out.measure_text(note, style, Some(width)).height.ceil();
    out.declare(Rect::new(vp.x + (vp.width - width) * 0.5, vp.y + pad, width, height)).text(note, style, theme.palette.secondary_text, TextAlign::Start)
        .max_lines(Some((height / style.line_height).round().max(1.0) as u32)).finish();
    Rect::new(vp.x, vp.y + pad + height, vp.width, (vp.height - pad - height).max(0.0))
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

pub fn wrapped_library_set_row_height<T, O>(out: &PaintCtx<'_, T, O>, m: &crate::CapyMetrics, width: f32, label: &str) -> f32 {
    let label_width = width - m.spacing.sm * 3.0 - m.icon.md;
    out.measure_text(label, m.typography.body, Some(label_width)).height.ceil() + m.spacing.sm * 2.0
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
    label_lines: u32,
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
        let pad = if label_lines > 1 { m.spacing.sm } else { m.drawer.padding };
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
        let label_w = (right - tx).max(8.0);
        let label_h = if label_lines == 1 { lh } else { out.measure_text(label, m.typography.body, Some(label_w)).height.min(lh * label_lines as f32) };
        let label_r = Rect::new(tx, rect.y + (rect.height - label_h) * 0.5, label_w, label_h);
        out.declare(label_r)
            .text(label, m.typography.body, fg, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(label_lines))
            .finish();
        chevron
    })
}

pub struct FontRowSpec<'a> {
    pub rect: Rect,
    pub name: &'a str,
    pub note: Option<&'a str>,
    pub note_below: bool,
    pub favorite: bool,
    pub picture: Option<(u64, [f32; 2])>,
    pub swipe_offset: f32,
    pub state: Interaction,
}

const FONT_ROW_PAD: [f32; 3] = [7.0, 12.0, 6.0];
const FONT_NOTE_GAP: f32 = 10.0;

pub fn font_row_height(theme: &CapyTheme, note_below: bool) -> f32 {
    let [top, _, bottom] = FONT_ROW_PAD;
    top + layer_ui::font_pictures::FONT_PICTURE_HEIGHT + 1.0 + theme.metrics.typography.caption.line_height * if note_below { 2.0 } else { 1.0 } + bottom
}

pub fn font_picture_width(row_width: f32) -> f32 { (row_width - FONT_ROW_PAD[1] * 2.0).max(16.0) }

fn font_star_width(theme: &CapyTheme, favorite: bool) -> f32 { if favorite { theme.metrics.icon.xs + theme.metrics.spacing.xs } else { 0.0 } }

pub fn font_note_fits<T, O>(out: &PaintCtx<'_, T, O>, theme: &CapyTheme, row_width: f32, name: &str, note: &str, favorite: bool) -> bool {
    let width = |text: &str| out.measure_text(text, theme.metrics.typography.caption, None).width.ceil();
    width(name) + font_star_width(theme, favorite) + FONT_NOTE_GAP + width(note) <= font_picture_width(row_width)
}

pub fn paint_font_row<T, O>(out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, key: impl Hash, spec: FontRowSpec<'_>) {
    let rect = spec.rect.translate(-spec.swipe_offset, 0.0);
    let paint = |out: &mut PaintCtx<'_, T, O>| out.press_surface(("font-row", key), rect, spec.state, theme.press(), |out, state| {
        let (m, c) = (&theme.metrics, &theme.palette);
        let [top, side, bottom] = FONT_ROW_PAD;
        let style = m.typography.caption;
        Button::new(CapyButton::ListRow, rect).state(state).paint(out, theme);
        let (x, width) = (rect.x + side, font_picture_width(rect.width));
        if let Some((texture, [w, h])) = spec.picture {
            let scale = (width / w).min(1.0);
            let room = layer_ui::font_pictures::FONT_PICTURE_HEIGHT;
            out.declare(Rect::new(x, rect.y + top + (room - h * scale) * 0.5, w * scale, h * scale)).image(texture, [0., 0., 1., 1.], c.text).finish();
        }
        let ink = if state.contains(Interaction::SELECTED) { c.text } else { c.secondary_text };
        let lines = if spec.note_below { 2.0 } else { 1.0 };
        let y = rect.max_y() - bottom - style.line_height * lines;
        let star = font_star_width(theme, spec.favorite);
        if spec.favorite {
            let size = m.icon.xs;
            out.declare(Rect::new(x, y + (style.line_height - size) * 0.5, size, size)).icon("layer-star-fill-symbolic", c.standalone_accent, None).finish();
        }
        let mut name_width = width - star;
        if let Some(note) = spec.note {
            let wanted = out.measure_text(note, style, None).width.ceil();
            let note_rect = if spec.note_below { Rect::new(x, y + style.line_height, width, style.line_height) } else {
                name_width -= wanted + FONT_NOTE_GAP;
                Rect::new(x + width - wanted, y, wanted, style.line_height)
            };
            out.declare(note_rect).text(note, style, ink, TextAlign::Start).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        }
        out.declare(Rect::new(x + star, y, name_width.max(8.0), style.line_height)).text(spec.name, style, ink, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
    });
    if spec.swipe_offset > 0.0 { out.with_clip(spec.rect, ctk_scene::Radii::ZERO, paint); } else { paint(out); }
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
