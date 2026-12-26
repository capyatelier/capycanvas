use std::ops::Range;

use ctk_scene::Rect;

use super::Size;

/// Placement of a child along one axis of its parent's extent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Span {
    /// Fills the extent minus `before` and `after`, never shrinking below `min`.
    Fill { before: f32, after: f32, min: f32 },
    /// Starts `offset` from the leading edge.
    Start { offset: f32, size: f32 },
    /// Centred in the extent.
    Center { size: f32 },
    /// Ends `inset` before the trailing edge.
    End { inset: f32, size: f32 },
}

impl Span {
    pub const FILL: Self = Self::Fill { before: 0.0, after: 0.0, min: 0.0 };

    pub const fn inset(pad: f32, min: f32) -> Self {
        Self::Fill { before: pad, after: pad, min }
    }

    pub const fn start(offset: f32, size: f32) -> Self {
        Self::Start { offset, size }
    }

    pub fn resolve(self, extent: f32) -> (f32, f32) {
        match self {
            Self::Fill { before, after, min } => (before, (extent - (before + after)).max(min)),
            Self::Start { offset, size } => (offset, size),
            Self::Center { size } => ((extent - size) * 0.5, size),
            Self::End { inset, size } => (extent - (inset + size), size),
        }
    }
}

/// Places a rect inside `parent` by one [`Span`] per axis.
pub fn place(parent: Rect, x: Span, y: Span) -> Rect {
    let (px, w) = x.resolve(parent.width);
    let (py, h) = y.resolve(parent.height);
    Rect::new(parent.x + px, parent.y + py, w, h)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Axis {
    #[default]
    Horizontal,
    Vertical,
}

/// Main-axis size of a [`Flex`] slot.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Main {
    Fixed(f32),
    /// Takes the space between the slots before it and the slots after it, which pack from the end.
    Fill { min: f32 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Slot {
    before: f32,
    main: Main,
    cross: Span,
    rect: Rect,
}

/// Row or column of slots separated by `gap`, or by a per-slot leading space.
/// Slots after a [`Main::Fill`] slot pack against the trailing edge.
#[derive(Clone, Debug, Default)]
pub struct Flex {
    axis: Axis,
    gap: f32,
    overflow: Option<f32>,
    window: Option<(f32, f32)>,
    slots: Vec<Slot>,
}

impl Flex {
    pub fn row() -> Self { Self { slots: Vec::with_capacity(8), ..Self::default() } }

    pub fn column() -> Self { Self { axis: Axis::Vertical, ..Self::row() } }

    pub fn gap(mut self, gap: f32) -> Self {
        self.gap = gap;
        self
    }

    /// Hides every slot from the first one that ends more than `tolerance` past the extent.
    pub fn overflow(mut self, tolerance: f32) -> Self {
        self.overflow = Some(tolerance);
        self
    }

    /// Hides slots that end before `lo` or start after `hi` on the main axis.
    pub fn window(mut self, lo: f32, hi: f32) -> Self {
        self.window = Some((lo, hi));
        self
    }

    pub fn slot(self, main: Main, cross: Span) -> Self {
        let before = if self.slots.is_empty() { 0.0 } else { self.gap };
        self.slot_after(before, main, cross)
    }

    pub fn slot_after(mut self, before: f32, main: Main, cross: Span) -> Self {
        self.slots.push(Slot { before, main, cross, rect: Rect::ZERO });
        self
    }

    /// Slot rects relative to `extent`, the shown range, and the main-axis content length.
    pub fn arrange(&self, extent: Size) -> (Vec<Rect>, Range<usize>, f32) {
        let mut laid = self.clone();
        let (shown, content) = laid.lay_out(extent);
        (laid.slots.iter().map(|slot| slot.rect).collect(), shown, content)
    }

    /// Rects of the shown slots placed inside `parent`.
    pub fn place(mut self, parent: Rect) -> impl ExactSizeIterator<Item = (usize, Rect)> {
        let (shown, _) = self.lay_out(Size::new(parent.width, parent.height));
        let start = shown.start;
        self.slots
            .into_iter()
            .skip(start)
            .take(shown.len())
            .enumerate()
            .map(move |(i, slot)| (start + i, slot.rect.translate(parent.x, parent.y)))
    }

    fn lay_out(&mut self, extent: Size) -> (Range<usize>, f32) {
        let horizontal = self.axis == Axis::Horizontal;
        let (main_extent, cross_extent) =
            if horizontal { (extent.width, extent.height) } else { (extent.height, extent.width) };
        let fill = self.slots.iter().position(|s| matches!(s.main, Main::Fill { .. }));
        let mut tail = main_extent;
        if let Some(f) = fill {
            for slot in self.slots[f + 1..].iter_mut().rev() {
                let size = match slot.main {
                    Main::Fixed(size) | Main::Fill { min: size } => size,
                };
                slot.rect = Rect::new(tail - size, 0.0, size, 0.0);
                tail = slot.rect.x - slot.before;
            }
        }
        let mut shown = 0..self.slots.len();
        let mut cursor = 0.0_f32;
        let leading = fill.map_or(self.slots.len(), |f| f + 1);
        for (i, slot) in self.slots.iter_mut().enumerate().take(leading) {
            cursor += slot.before;
            let size = match slot.main {
                Main::Fixed(size) => size,
                Main::Fill { min } => (tail - cursor).max(min),
            };
            if self.overflow.is_some_and(|tol| cursor + size > tail + tol) {
                shown.end = i;
                break;
            }
            slot.rect = Rect::new(cursor, 0.0, size, 0.0);
            cursor += size;
        }
        if let Some((lo, hi)) = self.window {
            let visible = |slot: &Slot| slot.rect.x + slot.rect.width >= lo && slot.rect.x <= hi;
            let first = self.slots[shown.clone()].iter().position(visible).map_or(shown.end, |p| p + shown.start);
            let last = self.slots[first..shown.end].iter().rposition(visible).map_or(first, |p| first + p + 1);
            shown = first..last;
        }
        for slot in &mut self.slots {
            let (pos, size) = (slot.rect.x, slot.rect.width);
            let (cpos, csize) = slot.cross.resolve(cross_extent);
            slot.rect = if horizontal { Rect::new(pos, cpos, size, csize) } else { Rect::new(cpos, pos, csize, size) };
        }
        (shown, if fill.is_some() { main_extent } else { cursor })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Grid {
    cols: usize,
    row_height: f32,
    gap: [f32; 2],
    min_cell: f32,
    fixed_width: Option<f32>,
    centered: bool,
    rtl: bool,
}

impl Grid {
    pub fn new(cols: usize, row_height: f32) -> Self {
        Self { cols: cols.max(1), row_height, ..Self::default() }
    }

    pub fn responsive(width: f32, min_cell: f32, gap_x: f32, row_height: f32) -> Self {
        let cols = (((width + gap_x) / (min_cell + gap_x).max(1.0)).floor() as usize).max(1);
        Self { cols, row_height, gap: [gap_x, 0.0], ..Self::default() }
    }

    pub fn responsive_clamped(
        width: f32,
        min_cell: f32,
        min_cols: usize,
        max_cols: usize,
        gap_x: f32,
        row_height: f32,
    ) -> Self {
        let lo = min_cols.max(1);
        let hi = max_cols.max(lo);
        let raw = ((width + gap_x) / (min_cell + gap_x).max(1.0)).floor() as usize;
        Self { cols: raw.clamp(lo, hi), row_height, gap: [gap_x, 0.0], ..Self::default() }
    }

    pub fn fixed_cells(width: f32, cell_size: [f32; 2], gap: [f32; 2], max_cols: Option<usize>) -> Self {
        let raw = (((width + gap[0]) / (cell_size[0] + gap[0]).max(1.0)).floor() as usize).max(1);
        let cols = match max_cols {
            Some(limit) => raw.min(limit.max(1)),
            None => raw,
        };
        Self {
            cols,
            row_height: cell_size[1],
            gap,
            min_cell: 0.0,
            fixed_width: Some(cell_size[0]),
            centered: false,
            rtl: false,
        }
    }

    pub fn gap(mut self, x: f32, y: f32) -> Self {
        self.gap = [x, y];
        self
    }

    pub fn min_cell(mut self, width: f32) -> Self {
        self.min_cell = width;
        self
    }

    pub fn row_height(mut self, height: f32) -> Self {
        self.row_height = height;
        self
    }

    pub fn centered(mut self, centered: bool) -> Self {
        self.centered = centered;
        self
    }

    pub fn rtl(mut self, rtl: bool) -> Self {
        self.rtl = rtl;
        self
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn gap_size(&self) -> [f32; 2] {
        self.gap
    }

    pub fn row_stride(&self) -> f32 {
        self.row_height + self.gap[1]
    }

    pub fn cell_width(&self, width: f32) -> f32 {
        match self.fixed_width {
            Some(fixed) => fixed.min(width),
            None => ((width - self.gap[0] * (self.cols - 1) as f32) / self.cols as f32).max(self.min_cell),
        }
    }

    fn row_origin_x(&self, width: f32, cell_w: f32) -> f32 {
        if self.centered && self.fixed_width.is_some() {
            let total_w = self.cols as f32 * cell_w + (self.cols - 1) as f32 * self.gap[0];
            ((width - total_w) * 0.5).floor()
        } else {
            0.0
        }
    }

    fn column_visual(&self, column: usize) -> usize {
        if self.rtl { self.cols - 1 - column } else { column }
    }

    pub fn cell(&self, width: f32, index: usize) -> Rect {
        let cell_w = self.cell_width(width);
        let col = self.column_visual(index % self.cols);
        let origin_x = self.row_origin_x(width, cell_w);
        Rect::new(
            origin_x + col as f32 * (cell_w + self.gap[0]),
            (index / self.cols) as f32 * self.row_stride(),
            cell_w,
            self.row_height,
        )
    }

    pub fn homogeneous_cell(&self, width: f32, index: usize) -> Rect {
        let columns = self.cols as f32;
        let column = self.column_visual(index % self.cols) as f32;
        let available = width - self.gap[0] * (columns - 1.);
        let minimum = (available / columns).floor().max(self.min_cell);
        let remainder = (available - minimum * columns).max(0.);
        Rect::new(column * (minimum + self.gap[0]) + remainder.min(column),
            (index / self.cols) as f32 * (self.row_height + self.gap[1]),
            minimum + (remainder - column).clamp(0., 1.), self.row_height)
    }

    pub fn rows(&self, count: usize) -> usize {
        count.div_ceil(self.cols)
    }

    pub fn height(&self, count: usize) -> f32 {
        let rows = self.rows(count);
        rows as f32 * self.row_height + rows.saturating_sub(1) as f32 * self.gap[1]
    }

    pub fn visible_rows(&self, total: usize, scroll_y: f32, viewport_height: f32) -> Range<usize> {
        super::visible_rows(self.rows(total), scroll_y, viewport_height, self.row_stride())
    }

    pub fn visible_cells(&self, total: usize, scroll_y: f32, viewport_height: f32) -> Range<usize> {
        let rows = self.visible_rows(total, scroll_y, viewport_height);
        (rows.start * self.cols).min(total)..(rows.end * self.cols).min(total)
    }

    pub fn prefetch_cells(
        &self,
        total: usize,
        scroll_y: f32,
        viewport_height: f32,
        extra_screens: f32,
    ) -> Range<usize> {
        let visible = self.visible_cells(total, scroll_y, viewport_height);
        let stride = self.row_stride();
        let total_rows = self.rows(total);
        if total_rows == 0 || stride <= 0.0 || viewport_height <= 0.0 {
            return visible;
        }
        let pad = (viewport_height * extra_screens.max(0.0)).max(0.0);
        let start_y = (scroll_y - pad).max(0.0);
        let end_y = (scroll_y + viewport_height + pad).max(start_y);
        let start_row = (start_y / stride).floor() as usize;
        let end_row = ((end_y / stride).ceil() as usize + 1).min(total_rows);
        let start = (start_row * self.cols).min(total).min(visible.start);
        let end = (end_row * self.cols).min(total).max(visible.end);
        start..end
    }

    pub fn slot_at(&self, width: f32, point: [f32; 2], total: usize) -> Option<usize> {
        if total == 0 || point[1] < 0.0 {
            return None;
        }
        let stride = self.row_stride();
        if stride <= 0.0 {
            return None;
        }
        let row = (point[1] / stride).floor() as usize;
        let y_in_row = point[1] - row as f32 * stride;
        if y_in_row > self.row_height {
            return None;
        }
        let cell_w = self.cell_width(width);
        let pitch_x = cell_w + self.gap[0];
        if pitch_x <= 0.0 {
            return None;
        }
        let origin_x = self.row_origin_x(width, cell_w);
        let rel_x = point[0] - origin_x;
        if rel_x < 0.0 {
            return None;
        }
        let visual_col = (rel_x / pitch_x).floor() as usize;
        if visual_col >= self.cols {
            return None;
        }
        let x_in_cell = rel_x - visual_col as f32 * pitch_x;
        if x_in_cell > cell_w {
            return None;
        }
        let logical_col = self.column_visual(visual_col);
        let index = row * self.cols + logical_col;
        (index < total).then_some(index)
    }
}

pub fn grid_nav(
    focused: usize,
    total: usize,
    cols: usize,
    rtl: bool,
    key: &crate::text_edit::KeyPress,
) -> Option<usize> {
    use crate::text_edit::{
        KEYSYM_DOWN, KEYSYM_END, KEYSYM_HOME, KEYSYM_LEFT, KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP,
        KEYSYM_RIGHT, KEYSYM_UP,
    };
    if total == 0 || key.modifiers.chorded() {
        return None;
    }
    let cols = cols.max(1);
    let current = focused.min(total - 1);
    let step_forward = |idx: usize| (idx + 1).min(total - 1);
    let step_back = |idx: usize| idx.saturating_sub(1);
    let next = match key.keysym {
        KEYSYM_LEFT => if rtl { step_forward(current) } else { step_back(current) },
        KEYSYM_RIGHT => if rtl { step_back(current) } else { step_forward(current) },
        KEYSYM_UP => current.saturating_sub(cols),
        KEYSYM_DOWN => (current + cols).min(total - 1),
        KEYSYM_HOME => 0,
        KEYSYM_END => total - 1,
        KEYSYM_PAGE_UP => current.saturating_sub(cols * 3),
        KEYSYM_PAGE_DOWN => (current + cols * 3).min(total - 1),
        _ => return None,
    };
    Some(next)
}

pub fn strip_natural_width(pad: f32, gap: f32, min_total: f32, widths: impl IntoIterator<Item = f32>) -> f32 {
    let (mut count, mut sum) = (0usize, 0.0_f32);
    for w in widths { sum += w; count += 1; }
    (pad * 2.0 + sum + gap * count.saturating_sub(1) as f32).max(min_total)
}

pub fn fit_strip<I>(rect: Rect, pad: f32, gap: f32, min_item: f32, widths: I, mut emit: impl FnMut(usize, Rect))
where I: IntoIterator<Item = f32>, I::IntoIter: Clone {
    let iter = widths.into_iter();
    let (mut count, mut sum) = (0usize, 0.0_f32);
    for w in iter.clone() { sum += w; count += 1; }
    let avail = (rect.width - pad * 2.0 - gap * count.saturating_sub(1) as f32).max(24.0);
    let scale = (avail / sum.max(1.0)).min(1.0);
    let mut x = rect.x + pad;
    for (idx, raw_w) in iter.enumerate() {
        let w = (raw_w * scale).max(min_item);
        emit(idx, Rect::new(x, rect.y, w, rect.height));
        x += w + gap;
    }
}

pub fn wrap(origin: [f32; 2], width: f32, gap: [f32; 2], sizes: impl IntoIterator<Item = Size>) -> (Vec<Rect>, f32) {
    let ([mut x, mut y], mut line, mut rects) = (origin, 0.0_f32, Vec::new());
    for size in sizes {
        if x > origin[0] && x + size.width > origin[0] + width {
            (x, y, line) = (origin[0], y + line + gap[1], 0.0);
        }
        rects.push(Rect::new(x, y, size.width, size.height));
        x += size.width + gap[0];
        line = line.max(size.height);
    }
    (rects, y + line - origin[1])
}

pub fn resize_rect_by_edges(start: Rect, delta: [f32; 2], min: [f32; 2], edges: [bool; 4]) -> Rect {
    let mut r = start;
    if edges[0] {
        let new_w = (r.width - delta[0]).max(min[0]);
        r.x += r.width - new_w;
        r.width = new_w;
    } else if edges[1] {
        r.width = (r.width + delta[0]).max(min[0]);
    }
    if edges[2] {
        let new_h = (r.height - delta[1]).max(min[1]);
        r.y += r.height - new_h;
        r.height = new_h;
    } else if edges[3] {
        r.height = (r.height + delta[1]).max(min[1]);
    }
    r
}
