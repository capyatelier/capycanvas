use std::sync::atomic::{AtomicU64, Ordering};

use ctk_scene::{Radii, Rect, Size, SurfaceId};

use crate::interaction::Interaction;
use crate::overlay::stack::{PopoverSurface, PopupItemLayout, PopupItemSpec, PopupModel};
use crate::paint::PaintCtx;
use crate::style::{MenuCatalog, MenuStyle, SurfaceTone};

static NEXT_POPOVER_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_popover_id() -> u64 {
    crate::hash_key(("popover", NEXT_POPOVER_ID.fetch_add(1, Ordering::Relaxed)))
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Popover<K> {
    open: Option<(K, u64)>,
    revision: u64,
}

impl<K: Copy + PartialEq> Popover<K> {
    pub fn open_key(&self) -> Option<K> { self.open.map(|(key, _)| key) }
    pub fn revision(&self) -> u64 { self.revision }
    pub fn generation(&self) -> Option<u64> { self.open.map(|(_, id)| id) }
    pub fn surface_id(&self) -> Option<SurfaceId> { self.generation().map(SurfaceId::popover) }

    pub fn open(&mut self, key: K) {
        self.open = Some((key, next_popover_id()));
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn toggle(&mut self, key: K) -> bool {
        let reopen = self.open_key() != Some(key);
        self.close();
        if reopen { self.open(key); }
        reopen
    }

    pub fn close(&mut self) -> bool {
        if self.open.take().is_none() { return false; }
        self.revision = self.revision.wrapping_add(1);
        true
    }

    pub fn dismiss(&mut self, generation: Option<u64>) -> bool {
        self.open.is_some_and(|(_, id)| generation.is_none_or(|g| g == id)) && self.close()
    }
}

pub enum PopoverBlock<A> {
    Items(Vec<Vec<PopupItemSpec<A>>>),
    Content(f32),
}

pub struct PopoverMenu<A> {
    pub surface: PopoverSurface,
    pub viewport: Rect,
    pub content_height: f32,
    pub rows: Vec<PopupItemLayout<A>>,
    pub content: Vec<Rect>,
    separators: Vec<Rect>,
}

impl<A> PopoverMenu<A> {
    pub fn place(blocks: Vec<PopoverBlock<A>>, min_width: f32, anchor: Rect, viewport: Rect, margin: f32, style: &MenuStyle) -> Self {
        let (mut rows, mut content, mut lines) = (Vec::new(), Vec::new(), Vec::new());
        let (mut y, mut width) = (style.pad_y, min_width.max(style.min_width));
        for (index, block) in blocks.into_iter().enumerate() {
            if index > 0 {
                lines.push(y + style.separator_height * 0.5);
                y += style.separator_height;
            }
            match block {
                PopoverBlock::Content(height) => {
                    content.push((y, height));
                    y += height;
                }
                PopoverBlock::Items(sections) => {
                    let model = PopupModel::<(), A>::from_sections(0, (), String::new(), sections, anchor, style, 0);
                    let (dy, base) = (y - style.pad_y, rows.len());
                    lines.extend(model.separator_ys.iter().map(|line| line + dy));
                    width = width.max(model.logical_size[0] as f32);
                    y += model.items.last().map_or(0., |last| last.rect.max_y() - style.pad_y);
                    rows.extend(model.items.into_iter().map(|mut row| {
                        row.index += base;
                        row.rect.y += dy;
                        row
                    }));
                }
            }
        }
        let surface = PopoverSurface::place(anchor, Size::new(width, y + style.pad_y), viewport, margin, style);
        let pane = surface.outline.rect;
        let body = Rect::new(pane.x, pane.y + style.pad_y, pane.width, (pane.height - style.pad_y * 2.).max(0.));
        let content_height = (y - style.pad_y).max(0.);
        let inner = |y: f32, height: f32| Rect::new(pane.x + style.pad_x, pane.y + y, (pane.width - style.pad_x * 2.).max(0.), height);
        for row in &mut rows { row.rect = inner(row.rect.y, row.rect.height); }
        Self {
            content: content.into_iter().map(|(y, height)| inner(y, height)).collect(),
            separators: lines.into_iter().map(|y| inner(y - 0.5, 1.)).collect(),
            surface, viewport: body, content_height, rows,
        }
    }

    pub fn paint_surface<T, O>(&self, ctx: &mut PaintCtx<'_, T, O>, style: &MenuStyle) {
        ctx.with_tone(SurfaceTone::Opaque, |ctx| self.surface.paint(ctx, style));
    }

    pub fn paint_body<C: Copy, T, O, Th: MenuCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, class: C, style: &MenuStyle, row_state: impl Fn(usize) -> Interaction,
    ) {
        ctx.with_tone(SurfaceTone::Opaque, |ctx| {
            for line in &self.separators {
                ctx.declare(*line).radii(Radii::uniform(0.5)).fill(style.separator_color).finish();
            }
            for row in &self.rows {
                let state = row_state(row.index);
                super::menu::paint_menu_item(ctx, class, row, [0., 0.], state, state.contains(Interaction::FOCUS_VISIBLE), theme);
            }
        });
    }

    pub fn paint<C: Copy, T, O, Th: MenuCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, class: C, style: &MenuStyle, row_state: impl Fn(usize) -> Interaction,
    ) {
        self.paint_surface(ctx, style);
        self.paint_body(ctx, theme, class, style, row_state);
    }
}

pub struct InlineMenu<A> {
    pub rows: Vec<PopupItemLayout<A>>,
    pub separators: Vec<Rect>,
    pub size: Size,
}

impl<A> InlineMenu<A> {
    pub fn place(sections: Vec<Vec<PopupItemSpec<A>>>, origin: [f32; 2], width: Option<f32>, style: &MenuStyle) -> Self {
        let model = PopupModel::<(), A>::from_sections(0, (), String::new(), sections, Rect::ZERO, style, 0);
        let natural = model.logical_size[0] as f32;
        let width = width.unwrap_or(natural);
        let row_width = (width - style.pad_x * 2.).max(0.);
        let height = model.items.last().map_or(0., |last| last.rect.max_y() - style.pad_y);
        let rows = model.items.into_iter().map(|mut row| {
            row.rect = Rect::new(origin[0] + style.pad_x, origin[1] + row.rect.y - style.pad_y, row_width, row.rect.height);
            row
        }).collect();
        let separators = model.separator_ys.into_iter().map(|y| Rect::new(origin[0] + style.pad_x, origin[1] + y - style.pad_y - 0.5, row_width, 1.)).collect();
        Self { rows, separators, size: Size::new(natural.max(width), height) }
    }

    pub fn paint<C: Copy, T, O, Th: MenuCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, class: C, style: &MenuStyle, offset: [f32; 2], row_state: impl Fn(usize) -> Interaction,
    ) {
        for line in &self.separators {
            ctx.declare(line.translate(offset[0], offset[1])).radii(Radii::uniform(0.5)).fill(style.separator_color).finish();
        }
        for row in &self.rows {
            let state = row_state(row.index);
            super::menu::paint_menu_item(ctx, class, row, offset, state, state.contains(Interaction::FOCUS_VISIBLE), theme);
        }
    }
}
