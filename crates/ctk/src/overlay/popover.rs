use std::hash::Hash;

use ctk_scene::{NonmodalTransient, Radii, Rect, Size};

use crate::interaction::Interaction;
use crate::overlay::stack::{ChoiceIndicator, PopoverSurface, PopupItemLayout, PopupItemSpec, PopupModel};
use crate::paint::PaintCtx;
use crate::style::{MenuCatalog, MenuStyle, SurfaceTone};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Popover<K> { open: Option<K>, serial: u64 }

impl<K: Copy + PartialEq> Popover<K> {
    pub fn open_key(&self) -> Option<K> { self.open }
    pub fn revision(&self) -> u64 { self.serial }
    pub fn generation(&self, owner: impl Hash) -> u64 { crate::hash_key((owner, self.serial)) }

    pub fn open(&mut self, key: K) {
        self.open = Some(key);
        self.serial = self.serial.wrapping_add(1);
    }

    pub fn toggle(&mut self, key: K) -> bool {
        let reopen = self.open != Some(key);
        self.close();
        if reopen { self.open(key); }
        reopen
    }

    pub fn close(&mut self) -> bool {
        if self.open.take().is_none() { return false; }
        self.serial = self.serial.wrapping_add(1);
        true
    }

    pub fn dismiss(&mut self, owner: impl Hash, generation: Option<u64>) -> bool {
        generation.is_none_or(|g| g == self.generation(owner)) && self.close()
    }
}

pub enum PopoverBlock<A> {
    Items(Vec<Vec<PopupItemSpec<A>>>),
    Content(f32),
}

pub struct PopoverMenu<A> {
    pub surface: PopoverSurface,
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
        let inner = |y: f32, height: f32| Rect::new(pane.x + style.pad_x, pane.y + y, (pane.width - style.pad_x * 2.).max(0.), height);
        for row in &mut rows { row.rect = inner(row.rect.y, row.rect.height); }
        Self {
            content: content.into_iter().map(|(y, height)| inner(y, height)).collect(),
            separators: lines.into_iter().map(|y| inner(y - 0.5, 1.)).collect(),
            surface, rows,
        }
    }

    pub fn transient(&self, generation: u64, opener: Rect) -> NonmodalTransient {
        NonmodalTransient { generation, opener, bounds: self.surface.outline }
    }

    pub fn paint<C: Copy, T, O, Th: MenuCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, class: C, style: &MenuStyle, row_state: impl Fn(usize) -> Interaction,
    ) {
        ctx.with_tone(SurfaceTone::Opaque, |ctx| {
            self.surface.paint(ctx, style);
            for line in &self.separators {
                ctx.declare(*line).radii(Radii::uniform(0.5)).fill(style.separator_color).finish();
            }
            for row in &self.rows {
                let state = row_state(row.index)
                    .with(Interaction::SELECTED, row.selected.is_some_and(ChoiceIndicator::active))
                    .with(Interaction::DISABLED, !row.enabled && !row.heading);
                super::menu::paint_menu_item(ctx, class, row, [0., 0.], state, theme);
            }
        });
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
            let state = row_state(row.index)
                .with(Interaction::SELECTED, row.selected.is_some_and(ChoiceIndicator::active))
                .with(Interaction::DISABLED, !row.enabled && !row.heading);
            super::menu::paint_menu_item(ctx, class, row, offset, state, theme);
        }
    }
}

pub struct PageReveal { pub progress: f32, pub rtl: bool }

impl PageReveal {
    pub fn paint<T, O>(
        &self, ctx: &mut PaintCtx<'_, T, O>, clip: Rect,
        parent: impl FnOnce(&mut PaintCtx<'_, T, O>), current: impl FnOnce(&mut PaintCtx<'_, T, O>, [f32; 2]),
    ) {
        let distance = clip.width * self.progress.clamp(0., 1.);
        if distance <= 0. { return current(ctx, [0., 0.]); }
        let exposed = if self.rtl { Rect::new(clip.max_x() - distance, clip.y, distance, clip.height) } else { Rect::new(clip.x, clip.y, distance, clip.height) };
        ctx.with_clip(exposed, Radii::ZERO, parent);
        ctx.with_clip(clip, Radii::ZERO, |ctx| current(ctx, [if self.rtl { -distance } else { distance }, 0.]));
    }
}
