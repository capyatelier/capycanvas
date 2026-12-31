use ctk::style::TypeStyle;
use ctk::{Border, Button, Interaction, PaintCtx};
use ctk_scene::{Color, Rect, TextAlign, TextTruncate};

use crate::{CAPY_ICONS, CapyButton, CapyTheme};

#[derive(Clone, Copy)]
pub struct ListRowLook {
    pub radius: f32,
    pub icon_size: f32,
    pub icon_gap: f32,
    pub end: f32,
    pub title: TypeStyle,
    pub detail: TypeStyle,
    pub detail_color: Color,
}

impl ListRowLook {
    pub fn library(theme: &CapyTheme) -> Self {
        let m = &theme.metrics;
        Self {
            radius: m.drawer.row_radius, icon_size: m.icon.md, icon_gap: m.spacing.sm, end: m.drawer.padding,
            title: m.typography.body, detail: m.typography.caption, detail_color: theme.palette.secondary_text,
        }
    }
}

#[derive(Clone, Copy)]
pub enum RowEnd<'a> {
    Plain,
    Count { text: &'a str, width: f32 },
    Taken(f32),
}

pub struct RowFold { pub start: f32, pub width: f32, pub open: bool }

pub struct ListRow<'a> {
    pub rect: Rect,
    pub rtl: bool,
    pub state: Interaction,
    pub ring: Option<Border>,
    pub fold: Option<RowFold>,
    pub icon: Option<(&'static str, Color)>,
    pub title_start: f32,
    pub title: (&'a str, Color),
    pub title_lines: u32,
    pub detail: Option<&'a str>,
    pub end: RowEnd<'a>,
}

pub fn with_dragged_row_opacity<T, O, R>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    dragged: bool,
    paint: impl FnOnce(&mut PaintCtx<'_, T, O>) -> R,
) -> R {
    if dragged { ctx.with_opacity(theme.metrics.form.drag_source_opacity, paint) } else { paint(ctx) }
}

impl ListRow<'_> {
    fn span(&self, start: f32, width: f32) -> (f32, f32) {
        (if self.rtl { self.rect.max_x() - start - width } else { self.rect.x + start }, width)
    }

    pub fn paint_frame<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, look: &ListRowLook) {
        let row = self.rect;
        Button::new(CapyButton::ListRow, row).radius(look.radius).state(self.state).paint(ctx, theme);
        if let Some(ring) = self.ring { ctx.declare(row).radius(look.radius).border(ring).finish(); }
    }

    pub fn paint_content<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, look: &ListRowLook) {
        let row = self.rect;

        if let Some((icon, color)) = self.icon {
            let (x, size) = self.span(self.title_start - look.icon_gap - look.icon_size, look.icon_size);
            ctx.declare(Rect::new(x, row.y + (row.height - size) * 0.5, size, size)).icon(icon, color, Some(size)).finish();
        }

        let [near, far] = if self.rtl { [TextAlign::End, TextAlign::Start] } else { [TextAlign::Start, TextAlign::End] };
        let text_start = self.title_start;
        let taken = match self.end {
            RowEnd::Plain => look.end,
            RowEnd::Count { width, .. } => look.end + width + theme.metrics.spacing.sm,
            RowEnd::Taken(width) => width,
        };
        let title_width = (row.width - text_start - taken).max(8.0);
        let (title_line, detail_line) = (look.title.line_height, look.detail.line_height);
        let title_height = if self.title_lines == 1 { title_line } else {
            ctx.measure_text(self.title.0, look.title, Some(title_width)).height.min(title_line * self.title_lines as f32)
        };
        let top = row.y + (row.height - title_height - self.detail.map_or(0.0, |_| detail_line)) * 0.5;
        let (x, width) = self.span(text_start, title_width);
        ctx.declare(Rect::new(x, top, width, title_height)).text(self.title.0, look.title, self.title.1, near)
            .text_truncate(TextTruncate::Ellipsis).max_lines(Some(self.title_lines)).finish();
        if let Some(detail) = self.detail {
            let (x, width) = self.span(text_start, (row.width - text_start - if let RowEnd::Taken(width) = self.end { width } else { look.end }).max(0.0));
            ctx.declare(Rect::new(x, top + title_height, width, detail_line)).text(detail, look.detail, look.detail_color, near)
                .text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        }
        if let RowEnd::Count { text, width } = self.end {
            let (x, width) = self.span(row.width - look.end - width, width);
            ctx.declare(Rect::new(x, top + (title_height - detail_line) * 0.5, width, detail_line))
                .text(text, look.detail, look.detail_color, far).text_truncate(TextTruncate::Ellipsis).max_lines(Some(1)).finish();
        }
        if let Some(RowFold { start, width, open }) = self.fold {
            let (x, width) = self.span(start, width);
            let turn = if open { 90.0 } else if self.rtl { 180.0 } else { 0.0 };
            ctx.declare(Rect::new(x, row.y, width, row.height))
                .icon(CAPY_ICONS.submenu_arrow, self.title.1, Some(theme.metrics.icon.chevron)).atlas_rotation(turn).finish();
        }
    }

    pub fn paint<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, look: &ListRowLook) {
        self.paint_frame(ctx, theme, look);
        self.paint_content(ctx, theme, look);
    }
}
