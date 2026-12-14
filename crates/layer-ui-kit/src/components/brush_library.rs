use ctk::layout::place;
use ctk::{Button, DialogStyle, Interaction, PaintCtx};
use ctk_scene::{Radii, Rect, TextAlign, TextTruncate};
use layer_ui::BRUSH_SETTINGS_SIDEBAR_WIDTH;

use crate::components::layer_row::paint_layer_drag_ghost;
use crate::metrics::brush_library as bl;
use crate::{CapyButton, CapyTheme};

pub fn brush_row_grip_hit_width() -> f32 {
    bl::GRIP_WIDTH + 14.0
}

pub fn default_row_width() -> f32 {
    280.0
}

pub fn default_set_width() -> f32 {
    160.0
}

pub struct LibraryDesktopLayout {
    pub sidebar: Rect,
    pub sidebar_border: Rect,
    pub search: Rect,
    pub sets_viewport: Rect,
    pub main: Rect,
}

impl LibraryDesktopLayout {
    pub fn compute(rect: Rect, theme: &CapyTheme) -> Self {
        let side_w = BRUSH_SETTINGS_SIDEBAR_WIDTH.min((rect.width * 0.42).max(120.0));
        let sidebar = Rect::new(rect.x, rect.y, side_w, rect.height);
        let sidebar_border = Rect::new(sidebar.max_x() - 1.0, sidebar.y, 1.0, sidebar.height);
        let main = Rect::new(sidebar.max_x(), rect.y, (rect.width - side_w).max(0.0), rect.height);
        let pad = theme.metrics.spacing.md;
        let search = Rect::new(
            sidebar.x + pad,
            sidebar.y + pad,
            (sidebar.width - pad * 2.0 - 1.0).max(0.0),
            bl::SEARCH_HEIGHT,
        );
        let list_top = search.max_y() + theme.metrics.spacing.sm;
        let sets_viewport = Rect::new(
            sidebar.x,
            list_top,
            (sidebar.width - 1.0).max(0.0),
            (sidebar.max_y() - list_top).max(0.0),
        );
        Self { sidebar, sidebar_border, search, sets_viewport, main }
    }

    pub fn paint_chrome<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, style: &DialogStyle, embedded: bool) {
        let sidebar_bg = if embedded { theme.drawer_sidebar(out, "rail") } else { theme.backdrop_sidebar(out, "rail") };
        out.declare(self.sidebar)
            .shape(style.shape)
            .radii(Radii::new(0.0, 0.0, 0.0, style.radius))
            .fill(sidebar_bg)
            .finish();
        out.declare(self.sidebar_border).fill(theme.palette.sidebar_border).finish();
    }
}

pub struct LibraryNarrowLayout {
    pub search: Rect,
    pub strip_viewport: Rect,
    pub divider: Rect,
    pub main: Rect,
}

impl LibraryNarrowLayout {
    pub fn compute(rect: Rect, theme: &CapyTheme) -> Self {
        let pad = theme.metrics.spacing.md;
        let search = Rect::new(rect.x + pad, rect.y + pad, (rect.width - pad * 2.0).max(0.0), bl::SEARCH_HEIGHT);
        let strip_y = search.max_y() + theme.metrics.spacing.sm;
        let strip_viewport = Rect::new(rect.x + pad, strip_y, (rect.width - pad * 2.0).max(0.0), bl::CHIP_STRIP_HEIGHT);
        let rule_y = strip_viewport.max_y() + theme.metrics.spacing.sm;
        let divider = Rect::new(rect.x, rule_y, rect.width, 1.0);
        let main = Rect::new(rect.x, rule_y + 1.0, rect.width, (rect.max_y() - rule_y - 1.0).max(0.0));
        Self { search, strip_viewport, divider, main }
    }

    pub fn paint_chrome<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        out.declare(self.divider).fill(theme.palette.sidebar_border).finish();
    }
}

pub struct LibraryMainLayout {
    pub bar: Option<Rect>,
    pub divider: Option<Rect>,
    pub list_viewport: Rect,
}

impl LibraryMainLayout {
    pub fn compute(rect: Rect, show_selection_bar: bool, show_header: bool) -> Self {
        if show_selection_bar {
            let bar = Rect::new(rect.x, rect.y, rect.width, bl::SELECTION_BAR_HEIGHT);
            let divider = Rect::new(rect.x, bar.max_y(), rect.width, 1.0);
            let list_viewport = Rect::new(rect.x, divider.max_y(), rect.width, (rect.max_y() - divider.max_y()).max(0.0));
            return Self { bar: Some(bar), divider: Some(divider), list_viewport };
        }
        if show_header {
            let bar = Rect::new(rect.x, rect.y, rect.width, bl::HEADER_ROW_HEIGHT);
            let divider = Rect::new(rect.x, bar.max_y(), rect.width, 1.0);
            let list_viewport = Rect::new(rect.x, divider.max_y(), rect.width, (rect.max_y() - divider.max_y()).max(0.0));
            return Self { bar: Some(bar), divider: Some(divider), list_viewport };
        }
        Self { bar: None, divider: None, list_viewport: rect }
    }

    pub fn paint_divider<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme) {
        if let Some(divider) = self.divider {
            out.declare(divider).fill(theme.palette.sidebar_border).finish();
        }
    }
}

pub fn narrow_chip_width<T, O>(out: &PaintCtx<'_, T, O>, theme: &CapyTheme, label: &str) -> f32 {
    (out.measure_text(label, theme.metrics.typography.body, None).width.ceil() + bl::CHIP_PAD_X * 2.0).max(56.0)
}

pub struct LibrarySetHeaderLayout {
    pub more_button: Option<Rect>,
    pub count_rect: Rect,
    pub title_rect: Rect,
    pub rename_field: Rect,
    pub rename_hit: Rect,
}

impl LibrarySetHeaderLayout {
    pub fn compute<T, O>(
        out: &PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        rect: Rect,
        has_menu: bool,
        count_text: &str,
        title: &str,
    ) -> Self {
        let m = &theme.metrics;
        let pad_x = m.spacing.lg;
        let mut right = rect.max_x() - pad_x;
        let more_button = has_menu.then(|| {
            let btn_sz = m.control_height.min(rect.height - m.spacing.xs);
            let btn_r = Rect::new(right - btn_sz, rect.y + (rect.height - btn_sz) * 0.5, btn_sz, btn_sz);
            right = btn_r.x - m.spacing.sm;
            btn_r
        });
        let count_w = out.measure_text(count_text, m.typography.caption, None).width.ceil().max(16.0);
        let count_rect = Rect::new(
            right - count_w,
            rect.y + (rect.height - m.typography.caption.line_height) * 0.5,
            count_w,
            m.typography.caption.line_height,
        );
        right = count_rect.x - m.spacing.sm;
        let title_area_w = (right - rect.x - pad_x).max(0.0);
        let lh = m.typography.header.line_height;
        let title_rect = Rect::new(rect.x + pad_x, rect.y + (rect.height - lh) * 0.5, title_area_w, lh);
        let field_h = m.control_height.min(rect.height - 4.0);
        let rename_field = Rect::new(title_rect.x, rect.y + (rect.height - field_h) * 0.5, title_area_w.min(240.0), field_h);
        let measured = out.measure_text(title, m.typography.header, None).width.ceil().min(title_rect.width);
        let rename_hit = Rect::new(title_rect.x, title_rect.y, measured.max(24.0), title_rect.height);
        Self { more_button, count_rect, title_rect, rename_field, rename_hit }
    }

    pub fn paint_count<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, count_text: &str) {
        out.declare(self.count_rect)
            .text(count_text, theme.metrics.typography.caption, theme.palette.secondary_text, TextAlign::End)
            .max_lines(Some(1))
            .finish();
    }

    pub fn paint_title<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, title: &str) {
        out.declare(self.title_rect)
            .text(title, theme.metrics.typography.header, theme.palette.text, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
    }
}

pub struct LibrarySelectionBarLayout {
    pub done: Rect,
    pub delete: Rect,
    pub export: Rect,
    pub copy: Rect,
    pub move_btn: Rect,
    pub count: Rect,
}

impl LibrarySelectionBarLayout {
    #[allow(clippy::too_many_arguments)]
    pub fn compute<T, O>(
        out: &PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        rect: Rect,
        move_lbl: &str,
        copy_lbl: &str,
        export_lbl: &str,
        del_lbl: &str,
        done_lbl: &str,
    ) -> Self {
        let m = &theme.metrics;
        let pad_x = m.spacing.md;
        let gap = m.spacing.xs;
        let btn_h = m.control_height.min(rect.height - m.spacing.sm);
        let btn_y = rect.y + (rect.height - btn_h) * 0.5;
        let mut right = rect.max_x() - pad_x;
        let mut next = |label: &str| {
            let w = (out.measure_text(label, m.typography.body, None).width.ceil() + m.spacing.lg * 1.5).max(48.0);
            let r = Rect::new(right - w, btn_y, w, btn_h);
            right = r.x - gap;
            r
        };
        let done = next(done_lbl);
        let delete = next(del_lbl);
        let export = next(export_lbl);
        let copy = next(copy_lbl);
        let move_btn = next(move_lbl);
        let count = Rect::new(
            rect.x + pad_x,
            rect.y + (rect.height - m.typography.body.line_height) * 0.5,
            (right - rect.x - pad_x).max(0.0),
            m.typography.body.line_height,
        );
        Self { done, delete, export, copy, move_btn, count }
    }

    pub fn paint_count<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, count_text: &str) {
        out.declare(self.count)
            .text(count_text, theme.metrics.typography.body, theme.palette.text, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
            .finish();
    }
}

pub struct LibraryEmptyLayout {
    pub text_rect: Rect,
    pub add_button: Option<Rect>,
}

impl LibraryEmptyLayout {
    pub fn compute<T, O>(
        out: &PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        vp: Rect,
        message: &str,
        add_label: Option<&str>,
    ) -> Self {
        let m = &theme.metrics;
        let max_w = (vp.width - m.spacing.xl * 2.0).max(80.0);
        let text_h = out.measure_text(message, m.typography.body, Some(max_w)).height.ceil();
        let block_h = text_h + if add_label.is_some() { m.spacing.md + bl::EMPTY_BUTTON_HEIGHT } else { 0.0 };
        let start_y = vp.y + ((vp.height - block_h) * 0.42).max(m.spacing.xl);
        let text_rect = Rect::new(vp.x + m.spacing.xl, start_y, max_w, text_h);
        let add_button = add_label.map(|label| {
            let btn_w = (out.measure_text(label, m.typography.body, None).width.ceil() + m.spacing.xl * 2.0).clamp(120.0, max_w);
            Rect::new(vp.x + (vp.width - btn_w) * 0.5, text_rect.max_y() + m.spacing.md, btn_w, bl::EMPTY_BUTTON_HEIGHT)
        });
        Self { text_rect, add_button }
    }

    pub fn paint_message<T, O>(&self, out: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, message: &str) {
        out.declare(self.text_rect)
            .text(message, theme.metrics.typography.body, theme.palette.secondary_text, TextAlign::Center)
            .max_lines(None)
            .finish();
    }
}

pub fn library_set_row_show_again_layout<T, O>(
    out: &PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    row_rect: Rect,
    label: &str,
) -> (Rect, Rect) {
    let m = &theme.metrics;
    let btn_w = (out.measure_text(label, m.typography.caption, None).width.ceil() + bl::SHOW_AGAIN_PAD_X * 1.5)
        .min(row_rect.width * 0.48)
        .max(48.0);
    let btn_h = (row_rect.height - m.spacing.xs * 2.0).max(22.0);
    let btn_r = Rect::new(row_rect.max_x() - btn_w - m.spacing.xs, row_rect.y + (row_rect.height - btn_h) * 0.5, btn_w, btn_h);
    let mut body_r = row_rect;
    body_r.width = (btn_r.x - row_rect.x - m.spacing.xs).max(16.0);
    (body_r, btn_r)
}

pub fn paint_library_button<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapyButton,
    rect: Rect,
    label: Option<&str>,
    icon: Option<&'static str>,
    state: Interaction,
) {
    let mut button = Button::new(class, rect).state(state);
    if let Some(label) = label { button = button.label(label); }
    if let Some(icon) = icon { button = button.icon(icon); }
    button.paint(out, theme);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_library_set_row<T, O>(
    out: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &'static str,
    label: &str,
    count: Option<usize>,
    state: Interaction,
    dimmed: bool,
    accent_ring: bool,
    drop_target: bool,
) {
    let (m, c) = (&theme.metrics, &theme.palette);
    Button::new(CapyButton::ListRow, rect).state(state).paint(out, theme);
    if accent_ring {
        let width = if drop_target { m.border.emphasis } else { m.border.selected };
        out.declare(rect).radius(m.radius.control).border(ctk::Border::new(c.accent, width)).finish();
    }
    let alpha = if dimmed { 0.45 } else { 1.0 };
    let fg = c.text.with_alpha(alpha);
    let icon_r = place(rect, ctk::layout::Span::start(m.spacing.sm, m.icon.md), ctk::layout::Span::Center { size: m.icon.md });
    out.declare(icon_r).icon(icon, fg, None).finish();
    let mut right = rect.max_x() - m.spacing.sm;
    if let Some(count) = count {
        let text = count.to_string();
        let cw = out.measure_text(&text, m.typography.caption, None).width.ceil().max(12.0);
        let cr = Rect::new(right - cw, rect.y + (rect.height - m.typography.caption.line_height) * 0.5, cw, m.typography.caption.line_height);
        out.declare(cr).text(text.as_str(), m.typography.caption, c.secondary_text.with_alpha(alpha), TextAlign::End).max_lines(Some(1)).finish();
        right = cr.x - m.spacing.sm;
    }
    let tx = icon_r.max_x() + m.spacing.sm;
    let lh = m.typography.body.line_height;
    let label_r = Rect::new(tx, rect.y + (rect.height - lh) * 0.5, (right - tx).max(8.0), lh);
    out.declare(label_r)
        .text(label, m.typography.body, fg, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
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
    refusal: Option<&str>,
) {
    let ghost = Rect::new(pos[0] + 10.0, pos[1] - 14.0, bl::DRAG_GHOST_WIDTH, 32.0);
    paint_layer_drag_ghost(out, theme, ghost, label);
    if let Some(reason) = refusal {
        paint_library_error_pill(out, theme, ghost, reason, bl::DROP_PILL_MAX_WIDTH);
    }
}
