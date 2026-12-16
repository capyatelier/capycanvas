use std::collections::HashMap;
use std::hash::Hash;

use accesskit::NodeId;
use ctk_scene::{Color, CursorIcon, GlassMode, Radii, Rect, ShapeKind, TextAlign, TextTruncate};

use crate::anim::Transition;
use crate::glass::ConcaveFillet;
use crate::interaction::Interaction;
use crate::paint::PaintCtx;
use crate::style::{BuildMeasureCtx, ContrastFill, TabBarCatalog, TypeStyle};

pub const TAB_FOOT_RADIUS: f32 = 6.0;
pub const GLASS_SEAM_OVERLAP: f32 = 1.0;

#[derive(Clone, Copy, Debug)]
struct Slide { from: f32, target: f32, start_ns: u64, transition: Transition }

impl Slide {
    fn progress(&self, now_ns: u64) -> Option<f32> { self.transition.progress(now_ns.saturating_sub(self.start_ns)) }

    fn sample(&self, now_ns: u64) -> f32 { self.progress(now_ns).map_or(self.target, |progress| self.from + (self.target - self.from) * progress) }
}

#[derive(Clone, Debug)]
pub struct TabSlideTracker<K>(HashMap<K, Slide>);

impl<K> Default for TabSlideTracker<K> {
    fn default() -> Self { Self(HashMap::new()) }
}

impl<K: Eq + Hash> TabSlideTracker<K> {
    pub fn new() -> Self { Self::default() }

    pub fn set_target(&mut self, key: K, target: f32, now_ns: u64, reduced_motion: bool, transition: Transition) {
        let current = self.0.get(&key).copied();
        if current.map_or(0.0, |slide| slide.target) == target { return; }
        let from = current.map_or(0.0, |slide| slide.sample(now_ns));
        self.0.insert(key, Slide { from, target, start_ns: now_ns, transition: transition.effective(reduced_motion) });
    }

    pub fn sample(&self, key: &K, fallback: f32, now_ns: u64) -> f32 { self.0.get(key).map_or(fallback, |slide| slide.sample(now_ns)) }
    pub fn is_active(&self, now_ns: u64) -> bool { self.0.values().any(|slide| slide.progress(now_ns).is_some()) }
    pub fn retain(&mut self, keep: impl Fn(&K) -> bool) { self.0.retain(|key, _| keep(key)); }
    pub fn clear(&mut self) { self.0.clear(); }
}

pub fn connected_radii(radius: f32, square_corners: [bool; 4]) -> Radii {
    Radii::uniform(radius).squared(square_corners)
}

pub struct TabBar<'a, C, S> {
    pub class: C,
    pub rect: Rect,
    pub top_radii: Radii,
    pub labels: &'a [S],
    pub active_idx: Option<usize>,
}

impl<C: Copy, S: AsRef<str>> TabBar<'_, C, S> {
    pub fn measured_widths(
        labels: &[S],
        text: TypeStyle,
        pad_x: f32,
        min_w: f32,
        measure: &mut BuildMeasureCtx<'_>,
    ) -> Vec<f32> {
        labels
            .iter()
            .map(|l| (measure.measure(l.as_ref(), text.size, text.weight, None).width + pad_x * 2.0).max(min_w))
            .collect()
    }

    pub fn paint<T, O, Th: TabBarCatalog<Class = C>>(&self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th) {
        EqualTabStrip {
            class: self.class,
            rect: self.rect,
            top_radii: self.top_radii,
            min_tab_w: None,
            pad_x: None,
            count: self.labels.len(),
            active_idx: self.active_idx,
        }
        .paint(ctx, theme, |idx| self.labels[idx].as_ref());
    }
}

pub struct EqualTabStrip<C> {
    pub class: C,
    pub rect: Rect,
    pub top_radii: Radii,
    pub min_tab_w: Option<f32>,
    pub pad_x: Option<f32>,
    pub count: usize,
    pub active_idx: Option<usize>,
}

impl<C: Copy> EqualTabStrip<C> {
    pub fn paint<T, O, S: AsRef<str>, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut label: impl FnMut(usize) -> S,
    ) {
        let base = theme.tab_bar_measure_style(self.class, ctx.tone);
        ctx.declare(self.rect).radii(self.top_radii).fill(base.strip_fill).finish();
        let min_tab_w = self.min_tab_w.unwrap_or(base.min_tab_width);
        let pad_x = self.pad_x.unwrap_or(base.pad_x);
        let tab_w = (self.rect.width / self.count.max(1) as f32).max(min_tab_w);
        for idx in 0..self.count {
            let tr = Rect::new(self.rect.x + idx as f32 * tab_w, self.rect.y, tab_w, self.rect.height);
            let state = Interaction::NONE.with(Interaction::SELECTED, self.active_idx == Some(idx));
            let style = theme.tab_bar_style(self.class, ctx.tone, state);
            if style.tab_fill.0[3] > 0.0 || style.tab_border.width > 0.0 || style.focus_ring.is_some() {
                ctx.declare(tr)
                    .radii(self.top_radii)
                    .fill(style.tab_fill)
                    .border(style.tab_border)
                    .focus_ring(style.focus_ring)
                    .finish();
            }
            let lh = style.text.line_height;
            let text_r = Rect::new(
                tr.x + pad_x,
                tr.y + (self.rect.height - lh) * 0.5,
                (tr.width - pad_x * 2.0).max(8.0),
                lh,
            );
            ctx.declare(text_r)
                .text(label(idx).as_ref(), style.text, style.text_color, TextAlign::Start)
                .text_truncate(TextTruncate::Ellipsis)
                .max_lines(Some(1))
                .finish();
        }
    }
}

pub struct DocumentTabBar<'a, C> {
    pub class: C,
    pub rect: Rect,
    pub title: &'a str,
    pub tab_count: usize,
    pub pad_x: f32,
    pub emit_hits: bool,
}

impl<C: Copy> DocumentTabBar<'_, C> {
    pub fn paint<T, O, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut make_hit: impl FnMut(usize) -> T,
    ) {
        let style = theme.tab_bar_style(self.class, ctx.tone, Interaction::SELECTED);
        let tr = Rect::new(
            self.rect.x + self.pad_x,
            self.rect.y + (self.rect.height - style.text.line_height) * 0.5,
            (self.rect.width - self.pad_x * 2.0).max(8.0),
            style.text.line_height,
        );
        ctx.declare(tr)
            .text(self.title, style.text, style.text_color, TextAlign::Center)
            .max_lines(Some(1))
            .finish();
        if self.emit_hits && self.tab_count > 0 {
            let tab_w = (self.rect.width / self.tab_count as f32).max(1.0);
            for idx in 0..self.tab_count {
                let tx = self.rect.x + idx as f32 * tab_w;
                let w = if idx + 1 == self.tab_count {
                    (self.rect.max_x() - tx).max(1.0)
                } else {
                    tab_w
                };
                ctx.hit_unconditional(Rect::new(tx, self.rect.y, w, self.rect.height), make_hit(idx));
            }
        }
    }
}

pub struct DockTabItem<S, I = &'static str> {
    pub natural_w: f32,
    pub label: S,
    pub icon: I,
    pub icon_size: f32,
    pub active: bool,
    pub show_icon: bool,
    pub show_name: bool,
    pub hover_bottom: [i8; 2],
    pub preview_dx: f32,
    pub dragged_x_w: Option<(f32, f32)>,
}

#[derive(Clone, Copy)]
pub struct DockGripIcon {
    pub name: &'static str,
    pub size: f32,
    pub offset: f32,
}

impl DockGripIcon {
    pub fn paint<T, O>(self, ctx: &mut PaintCtx<'_, T, O>, slot: Rect, color: Color, rotated: bool) {
        if slot.is_empty() || self.name.is_empty() { return; }
        let size = self.size.min(slot.width).min(slot.height);
        let (x, y, angle) = if rotated { (0., self.offset, 90.) } else { (self.offset, 0., 0.) };
        let glyph = Rect::new(slot.x + (slot.width - size) * 0.5 + x,
            slot.y + (slot.height - size) * 0.5 + y, size, size);
        ctx.declare(glyph).icon(self.name, color, None).atlas_rotation(angle).finish();
    }
}

pub struct DockTabBar<'a, C, S, I = &'static str> {
    pub class: C,
    pub rect: Rect,
    pub radii: Radii,
    pub top_radius: f32,
    pub foot_radius: f32,
    pub grip_size: [f32; 2],
    pub grip_icon: DockGripIcon,
    pub grip_color: Option<Color>,
    pub glass_mode: Option<GlassMode>,
    pub include_in_backdrops: bool,
    pub dragging: bool,
    pub scroll_offset: f32,
    pub items: &'a [DockTabItem<S, I>],
    pub focus_nodes: &'a [NodeId],
}

#[derive(Clone, Debug, PartialEq)]
pub struct DockTabAllocation {
    pub clip: Rect,
    pub tabs: Vec<Rect>,
    pub grip: Rect,
    pub scroll_max: f32,
    pub scroll_offset: f32,
}

impl DockTabAllocation {
    pub fn visible_tab(&self, index: usize) -> Option<Rect> {
        self.tabs.get(index).map(|r| r.intersect(self.clip))
    }

    pub fn translated(mut self, offset: [f32; 2]) -> Self {
        if offset != [0.0, 0.0] {
            let translate = |r: Rect| r.translate(offset[0], offset[1]);
            self.clip = translate(self.clip);
            self.grip = translate(self.grip);
            for rect in &mut self.tabs { *rect = translate(*rect); }
        }
        self
    }

    fn offset_by(&self, current: f32, delta: f32) -> f32 {
        let offset = (current + delta).clamp(0.0, self.scroll_max);
        if (offset - current).abs() > TAB_SCROLL_EPSILON { offset } else { current }
    }

    pub fn scroll_by(&self, pos: [f32; 2], current: f32, delta: [f32; 2]) -> Option<f32> {
        if !self.clip.contains(pos) || self.scroll_max <= 0.0 { return None; }
        let delta = if delta[0].abs() > TAB_SCROLL_EPSILON { delta[0] } else { delta[1] };
        Some(self.offset_by(current, delta))
    }

    pub fn reveal_offset(&self, index: usize, current: f32) -> Option<f32> {
        if self.clip.is_empty() { return None; }
        let tab = self.tabs.get(index)?.translate(self.scroll_offset - current, 0.0);
        if self.scroll_max <= 0.0 { return Some(current); }
        let delta = super::scrollbar::reveal_delta(tab.x, tab.width, self.clip.x, self.clip.width);
        Some(self.offset_by(current, delta))
    }
}

fn paint_tab_surface<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    rect: Rect,
    radii: Radii,
    color: Color,
    glass_mode: Option<GlassMode>,
) {
    if rect.is_empty() || color.0[3] <= 0.0 {
        return;
    }
    let el = ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle);
    match glass_mode {
        Some(mode) => el.glass(color, mode).finish(),
        None => el.fill(color).finish(),
    };
}

fn paint_glass_part<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    rect: Rect,
    radii: Radii,
    fill: ContrastFill,
    mode: GlassMode,
    include_in_backdrops: bool,
) {
    if rect.is_empty() {
        return;
    }
    if include_in_backdrops {
        ctx.push_still_backdrop(rect, radii, ShapeKind::Squircle, Some(fill.rule));
    }
    ctx.declare(rect).radii(radii).shape(ShapeKind::Squircle).glass(fill.fallback, mode).contrast(Some(fill.rule)).finish();
}

fn selected_glass_parts(strip: Rect, strip_corners: [f32; 2], tab: Rect, top_radius: f32, foot_r: f32) -> Vec<(Rect, Radii)> {
    let flush = [tab.x <= strip.x + 0.5, tab.max_x() >= strip.max_x() - 0.5];
    let [x0, x1] = [if flush[0] { strip.x } else { tab.x }, if flush[1] { strip.max_x() } else { tab.max_x() }];
    let tab = Rect::new(x0, tab.y, x1 - x0, tab.height);
    if (0..2).any(|side| flush[side] && tab.width < strip_corners[side]) {
        return vec![(strip, Radii::new(strip_corners[0], strip_corners[1], 0.0, 0.0))];
    }
    let design = top_radius.min(strip.height).max(0.0);
    let [r_tl, r_tr] = match flush {
        [true, false] => [strip_corners[0], design.min(tab.width - strip_corners[0])],
        [false, true] => [design.min(tab.width - strip_corners[1]), strip_corners[1]],
        _ => [0, 1].map(|side| if flush[side] { strip_corners[side] } else { design }.min(tab.width * 0.5)),
    };
    let band_x = if flush[0] { tab.x + r_tl } else { strip.x };
    let band_end = if flush[1] { tab.max_x() - r_tr } else { strip.max_x() };
    let band_radii = Radii::new(if flush[0] { 0.0 } else { strip_corners[0] }, if flush[1] { 0.0 } else { strip_corners[1] }, 0.0, 0.0);
    let foot_y = strip.max_y() - foot_r;
    let overlap = GLASS_SEAM_OVERLAP;
    let mut parts = vec![
        (Rect::new(band_x, strip.y, (band_end - band_x).max(0.0), strip.height), band_radii),
        (Rect::new(tab.x, tab.y, tab.width, tab.height + overlap), Radii::new(r_tl, r_tr, 0.0, 0.0)),
    ];
    if foot_r > 0.0 && tab.x - foot_r >= strip.x {
        parts.push((Rect::new(tab.x - foot_r, foot_y, foot_r + overlap, foot_r + overlap), Radii::new(-foot_r, 0.0, 0.0, 0.0)));
    }
    if foot_r > 0.0 && tab.max_x() + foot_r <= strip.max_x() {
        parts.push((Rect::new(tab.max_x() - overlap, foot_y, foot_r + overlap, foot_r + overlap), Radii::new(0.0, -foot_r, 0.0, 0.0)));
    }
    parts
}

fn hover_feet(face: Rect, bottom: [i8; 2]) -> impl Iterator<Item = (Rect, Radii)> {
    let left = (bottom[0] < 0).then(|| {
        let r = f32::from(-bottom[0]);
        (Rect::new(face.x - r, face.max_y() - r, r + GLASS_SEAM_OVERLAP, r), Radii::new(-r, 0.0, 0.0, 0.0))
    });
    let right = (bottom[1] < 0).then(|| {
        let r = f32::from(-bottom[1]);
        (Rect::new(face.max_x() - GLASS_SEAM_OVERLAP, face.max_y() - r, r + GLASS_SEAM_OVERLAP, r), Radii::new(0.0, -r, 0.0, 0.0))
    });
    left.into_iter().chain(right)
}

const TAB_SCROLL_EPSILON: f32 = 0.01;
const TAB_TRAILING_PAD: f32 = 6.0;
const TAB_WIDTH_SLOP: f32 = 2.0;

impl DockTabBar<'_, (), &str> {
    pub fn natural_item_width(
        text_width: f32,
        show_icon: bool,
        icon_size: f32,
        style: &crate::style::TabBarStyle,
    ) -> f32 {
        let icon_sz = if icon_size > 0.0 { icon_size } else { style.icon_size };
        let icon_span = if show_icon { icon_sz + style.icon_gap } else { 0.0 };
        style.pad_x + icon_span + text_width.ceil() + TAB_TRAILING_PAD + TAB_WIDTH_SLOP
    }
}

impl<C: Copy, S: AsRef<str>> DockTabBar<'_, C, S> {
    pub fn paint<T: PartialEq + Hash, O, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        make_tab_hit: impl FnMut(usize) -> T,
        drag_hit: T, grip_hit: T,
    ) -> DockTabAllocation {
        self.paint_with_icons(ctx, theme, make_tab_hit, drag_hit, grip_hit, |ctx, icon, rect, tint, _| {
            ctx.declare(rect).icon(icon, tint, Some(rect.width)).finish();
        })
    }
}

impl<C: Copy, S: AsRef<str>, I: Copy> DockTabBar<'_, C, S, I> {
    pub fn paint_with_icons<T: PartialEq + Hash, O, Th: TabBarCatalog<Class = C>>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &Th, mut make_tab_hit: impl FnMut(usize) -> T,
        drag_hit: T, grip_hit: T, paint_icon: impl Fn(&mut PaintCtx<'_, T, O>, I, Rect, Color, Interaction),
    ) -> DockTabAllocation {
        let base = theme.tab_bar_measure_style(self.class, ctx.tone);
        let grip_slot_w = self.grip_size[0].clamp(0.0, self.rect.width.max(0.0));
        let grip_height = self.grip_size[1].clamp(0.0, self.rect.height.max(0.0));
        let grip = Rect::new(self.rect.max_x() - grip_slot_w,
            self.rect.y + (self.rect.height - grip_height) * 0.5, grip_slot_w, grip_height);
        let tabs_clip_r = Rect::new(
            self.rect.x,
            self.rect.y,
            (self.rect.width - grip_slot_w).max(0.0),
            self.rect.height,
        );
        let top_radius = if self.top_radius > 0.0 { self.top_radius } else { base.tab_radius };
        let foot_r = self.foot_radius.min(self.rect.height).max(0.0);

        struct PreparedTab<T> {
            idx: usize,
            draw_r: Rect,
            hit_r: Rect,
            hit: T,
            dragged: bool,
        }

        let mut prepared = Vec::with_capacity(self.items.len());
        let mut tab_rects = Vec::with_capacity(self.items.len());
        let total: f32 = self.items.iter().map(|item| item.natural_w.max(base.min_tab_width)).sum();
        let scroll_max = (total - tabs_clip_r.width).max(0.0);
        let scroll_offset = self.scroll_offset.clamp(0.0, scroll_max);
        let mut x = self.rect.x - scroll_offset;
        let mut active_paint_r: Option<Rect> = None;

        for (idx, item) in self.items.iter().enumerate() {
            let w = item.natural_w.max(base.min_tab_width);
            let base_r = Rect::new(x, self.rect.y, w, self.rect.height);
            let hit_r = base_r.intersect(tabs_clip_r);
            tab_rects.push(base_r);
            let dragged = item.dragged_x_w.is_some();
            let draw_r = item.dragged_x_w.map_or_else(
                || base_r.translate(item.preview_dx, 0.0),
                |(dx, dw)| Rect::new(dx, self.rect.y, dw, self.rect.height),
            );
            let hit = make_tab_hit(idx);
            if item.active {
                let clamped = if dragged {
                    draw_r.intersect(self.rect)
                } else {
                    draw_r.intersect(tabs_clip_r)
                };
                if !clamped.is_empty() {
                    active_paint_r = Some(clamped);
                }
            }
            prepared.push(PreparedTab { idx, draw_r, hit_r, hit, dragged });
            x += w;
        }

        let strip_radii = Radii::new(self.radii.0[0], self.radii.0[1], 0.0, 0.0);
        let tab_cursor = if self.dragging { CursorIcon::Grabbing } else { CursorIcon::Default };
        let grip_cursor = if self.dragging { CursorIcon::Grabbing } else { CursorIcon::Grab };

        let contrast = self.glass_mode.and_then(|mode| ContrastFill::over_canvas(base.strip_contrast, mode).map(|strip| (strip, mode)));
        let active_style = active_paint_r.and_then(|_| prepared.iter().find(|entry| self.items[entry.idx].active)).map(|active| {
            let state = ctx.interaction_for(&active.hit, self.focus_nodes.get(active.idx).copied()).with(Interaction::SELECTED, true);
            theme.tab_bar_style(self.class, ctx.tone, state)
        });
        let selected = contrast.and_then(|(_, mode)| active_style.and_then(|style| style.selected_contrast).map(|panel| (panel, mode)));
        if let Some((strip, mode)) = contrast {
            let corners = [self.radii.0[0], self.radii.0[1]];
            match selected.zip(active_paint_r) {
                Some(((panel, _), ar)) => {
                    let parts = selected_glass_parts(self.rect, corners, ar, top_radius, foot_r);
                    for (idx, (rect, radii)) in parts.into_iter().enumerate() {
                        paint_glass_part(ctx, rect, radii, if idx == 0 { strip } else { panel }, mode, self.include_in_backdrops);
                    }
                }
                None => paint_glass_part(ctx, self.rect, strip_radii, strip, mode, self.include_in_backdrops),
            }
        }
        ctx.with_clip(self.rect, strip_radii, |ctx| {
            if let (Some(ar), Some(active_style)) = (active_paint_r, active_style) {
                let active_fill = ctx.transition_fill(if selected.is_some() { Color::TRANSPARENT } else { active_style.tab_fill }, active_style.transition);
                let strip_fill = base.strip_fill;
                let r_top = top_radius.min(ar.width * 0.5).min(self.rect.height).max(0.0);
                let flush_left = ar.x <= self.rect.x + 0.5;
                let flush_right = ar.max_x() >= self.rect.max_x() - 0.5;
                let r_tl = if flush_left { self.radii.0[0].min(ar.width * 0.5) } else { r_top };
                let r_tr = if flush_right { self.radii.0[1].min(ar.width * 0.5) } else { r_top };
                let feet = match selected {
                    Some(_) => {
                        ctx.transition_control_value("glass hover", 0.0, None);
                        [false; 2]
                    }
                    None => {
                        if ar.x > self.rect.x {
                            let left_r = Rect::new(
                                self.rect.x - foot_r,
                                self.rect.y,
                                (ar.x - self.rect.x) + foot_r,
                                self.rect.height,
                            );
                            paint_tab_surface(
                                ctx,
                                left_r,
                                Radii::new(0.0, 0.0, foot_r, 0.0),
                                strip_fill,
                                self.glass_mode,
                            );
                        }
                        if ar.max_x() < self.rect.max_x() {
                            let right_r = Rect::new(
                                ar.max_x(),
                                self.rect.y,
                                (self.rect.max_x() - ar.max_x()) + foot_r,
                                self.rect.height,
                            );
                            paint_tab_surface(
                                ctx,
                                right_r,
                                Radii::new(0.0, 0.0, 0.0, foot_r),
                                strip_fill,
                                self.glass_mode,
                            );
                        }
                        if r_tl > 0.0 && !flush_left {
                            ConcaveFillet {
                                rect: Rect::new(ar.x, self.rect.y, r_tl, r_tl),
                                radii: Radii::new(0.0, 0.0, r_tl, 0.0),
                                fill: strip_fill,
                            }
                            .draw(ctx);
                        }
                        if r_tr > 0.0 && !flush_right {
                            ConcaveFillet {
                                rect: Rect::new(ar.max_x() - r_tr, self.rect.y, r_tr, r_tr),
                                radii: Radii::new(0.0, 0.0, 0.0, r_tr),
                                fill: strip_fill,
                            }
                            .draw(ctx);
                        }
                        paint_tab_surface(
                            ctx,
                            ar,
                            Radii::new(r_tl, r_tr, 0.0, 0.0),
                            active_fill,
                            self.glass_mode,
                        );
                        [ar.x > self.rect.x, ar.max_x() < self.rect.max_x()].map(|open| open && foot_r > 0.0)
                    }
                };
                if feet[0] {
                    ConcaveFillet {
                        rect: Rect::new(ar.x - foot_r, self.rect.max_y() - foot_r, foot_r, foot_r),
                        radii: Radii::new(foot_r, 0.0, 0.0, 0.0),
                        fill: active_fill,
                    }
                    .draw(ctx);
                }
                if feet[1] {
                    ConcaveFillet {
                        rect: Rect::new(ar.max_x(), self.rect.max_y() - foot_r, foot_r, foot_r),
                        radii: Radii::new(0.0, foot_r, 0.0, 0.0),
                        fill: active_fill,
                    }
                    .draw(ctx);
                }
            } else if contrast.is_none() {
                paint_tab_surface(ctx, self.rect, strip_radii, base.strip_fill, self.glass_mode);
            }

            let paint_content = |ctx: &mut PaintCtx<'_, T, O>,
                                 item: &DockTabItem<S, I>,
                                 draw_r: Rect,
                                 style: &crate::style::TabBarStyle, state: Interaction| {
                let show_name = item.show_name && draw_r.width >= style.min_text_width;
                let mut cx = draw_r.x + style.pad_x;
                if item.show_icon {
                    let sz = item.icon_size.min(draw_r.height).min(draw_r.width);
                    let ix = if show_name { cx } else { draw_r.x + (draw_r.width - sz) * 0.5 };
                    let ir = Rect::new(ix, draw_r.y + (draw_r.height - sz) * 0.5, sz, sz);
                    paint_icon(ctx, item.icon, ir, style.icon_color, state);
                    cx += sz + style.icon_gap;
                }
                if show_name {
                    let lh = style.text.line_height;
                    let tr = Rect::new(
                        cx,
                        draw_r.y + (draw_r.height - lh) * 0.5,
                        (draw_r.max_x() - cx - TAB_TRAILING_PAD).max(8.0),
                        lh,
                    );
                    ctx.declare(tr)
                        .text(item.label.as_ref(), style.text, style.text_color, TextAlign::Start)
                        .text_truncate(TextTruncate::Ellipsis)
                        .max_lines(Some(1))
                        .finish();
                }
            };

            let active = prepared.iter().find(|entry| self.items[entry.idx].active);
            let exposed = match active.filter(|entry| entry.dragged) {
                Some(entry) => {
                    let left = entry.draw_r.x.clamp(tabs_clip_r.x, tabs_clip_r.max_x());
                    let right = entry.draw_r.max_x().clamp(left, tabs_clip_r.max_x());
                    [Rect::new(tabs_clip_r.x, tabs_clip_r.y, left - tabs_clip_r.x, tabs_clip_r.height),
                     Rect::new(right, tabs_clip_r.y, tabs_clip_r.max_x() - right, tabs_clip_r.height)]
                }
                None => [tabs_clip_r, Rect::ZERO],
            };
            for visible in exposed.into_iter().filter(|rect| !rect.is_empty()) {
                ctx.with_clip(visible, Radii::ZERO, |ctx| {
                    for entry in &prepared {
                        let item = &self.items[entry.idx];
                        let foot = item.hover_bottom.map(|radius| f32::from(radius).abs());
                        if item.active || entry.draw_r.expand(foot[0].max(foot[1])).intersect(visible).is_empty() {
                            continue;
                        }
                        let state = ctx.interaction_for(&entry.hit, self.focus_nodes.get(entry.idx).copied())
                            .with(Interaction::SELECTED, false);
                        let style = theme.tab_bar_style(self.class, ctx.tone, state);
                        let hover_glass = contrast.and(style.tab_contrast);
                        let tab_fill = ctx.transition_fill(if hover_glass.is_some() { Color::TRANSPARENT } else { style.tab_fill }, style.transition);
                        let r_top = top_radius.min(entry.draw_r.width * 0.5).min(self.rect.height);
                        let flush_left = entry.idx == 0 && entry.draw_r.x <= self.rect.x + 0.5;
                        let r_tl = if flush_left { self.radii.0[0].min(entry.draw_r.width * 0.5) } else { r_top };
                        let bl = f32::from(item.hover_bottom[0]).max(0.0);
                        let br = f32::from(item.hover_bottom[1]).max(0.0);
                        if let Some(hover) = hover_glass {
                            let hovered = state.is_hovered() && !state.is_disabled();
                            let progress = ctx.transition_control_value("glass hover", f32::from(u8::from(hovered)), style.transition);
                            if progress > 0.0 {
                                ctx.with_opacity(progress, |ctx| {
                                    let face = (entry.draw_r, Radii::new(r_tl, r_top, br, bl));
                                    for (rect, radii) in std::iter::once(face).chain(hover_feet(entry.draw_r, item.hover_bottom)) {
                                        ctx.declare(rect)
                                            .radii(radii)
                                            .shape(ShapeKind::Squircle)
                                            .glass(hover.fallback, GlassMode::MovingOwnsBlur)
                                            .contrast(Some(hover.rule))
                                            .finish();
                                    }
                                });
                            }
                        }
                        if tab_fill.0[3] > 0.0 || style.focus_ring.is_some() {
                            ctx.declare(entry.draw_r)
                                .radii(Radii::new(r_tl, r_top, br, bl))
                                .shape(ShapeKind::Squircle)
                                .fill(tab_fill)
                                .focus_ring(style.focus_ring)
                                .finish();
                            if tab_fill.0[3] > 0.0 {
                                if item.hover_bottom[0] < 0 {
                                    let r = f32::from(-item.hover_bottom[0]);
                                    ConcaveFillet {
                                        rect: Rect::new(entry.draw_r.x - r, entry.draw_r.max_y() - r, r, r),
                                        radii: Radii::new(r, 0.0, 0.0, 0.0),
                                        fill: tab_fill,
                                    }
                                    .draw(ctx);
                                }
                                if item.hover_bottom[1] < 0 {
                                    let r = f32::from(-item.hover_bottom[1]);
                                    ConcaveFillet {
                                        rect: Rect::new(entry.draw_r.max_x(), entry.draw_r.max_y() - r, r, r),
                                        radii: Radii::new(0.0, r, 0.0, 0.0),
                                        fill: tab_fill,
                                    }
                                    .draw(ctx);
                                }
                            }
                        }
                        paint_content(ctx, item, entry.draw_r, &style, state);
                    }
                });
            }
            if let Some(entry) = active {
                let item = &self.items[entry.idx];
                let state = ctx.interaction_for(&entry.hit, self.focus_nodes.get(entry.idx).copied()).with(Interaction::SELECTED, true);
                let style = theme.tab_bar_style(self.class, ctx.tone, state);
                ctx.with_clip(tabs_clip_r, Radii::ZERO, |ctx| {
                    if !entry.dragged && let Some(ring) = style.focus_ring {
                        let radius = top_radius.min(entry.draw_r.width * 0.5).min(self.rect.height);
                        ctx.declare(entry.draw_r).radii(Radii::new(radius, radius, 0., 0.))
                            .shape(ShapeKind::Squircle).focus_ring(Some(ring)).finish();
                    }
                    paint_content(ctx, item, entry.draw_r, &style, state);
                });
            }
            for entry in prepared {
                if !entry.hit_r.is_empty() { ctx.hit_cursor(entry.hit_r, tab_cursor, entry.hit); }
            }

            self.grip_icon.paint(ctx, grip, self.grip_color.unwrap_or(base.grip_dot_color), false);
        });

        let grip_x = x.min(self.rect.max_x() - grip_slot_w);
        let drag_region = Rect::new(
            grip_x,
            self.rect.y,
            (self.rect.max_x() - grip_x).max(grip_slot_w),
            self.rect.height,
        );
        ctx.hit_cursor(drag_region, grip_cursor, drag_hit);
        ctx.hit_cursor(grip, grip_cursor, grip_hit);
        DockTabAllocation { clip: tabs_clip_r, tabs: tab_rects, grip, scroll_max, scroll_offset }
    }
}

pub struct SheetColumn<C> {
    pub class: C,
    pub bounds: Rect,
    pub pad: f32,
    pub title_gap: f32,
    pub bottom_gap: f32,
    pub count: usize,
}

impl<C: Copy> SheetColumn<C> {
    pub fn paint<T, O, S: AsRef<str>, Th: TabBarCatalog<Class = C>>(
        &self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &Th,
        mut title: impl FnMut(usize) -> S,
        mut on_body: impl FnMut(usize, Rect, &mut PaintCtx<'_, T, O>),
    ) {
        let style = theme.tab_bar_style(self.class, ctx.tone, Interaction::SELECTED);
        let per_h = (self.bounds.height / self.count.max(1) as f32).max(24.0);
        for idx in 0..self.count {
            let py = self.bounds.y + idx as f32 * per_h;
            let title_r = Rect::new(
                self.bounds.x + self.pad,
                py,
                (self.bounds.width - self.pad * 2.0).max(8.0),
                style.text.line_height,
            );
            ctx.declare(title_r)
                .text(title(idx).as_ref(), style.text, style.text_color, TextAlign::Start)
                .max_lines(Some(1))
                .finish();
            let body = Rect::new(
                self.bounds.x,
                py + self.title_gap,
                self.bounds.width,
                (per_h - self.title_gap - self.bottom_gap).max(0.0),
            );
            if body.width >= 4.0 && body.height >= 4.0 {
                on_body(idx, body, ctx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::retained::SubtreeBuilder;
    use crate::style::{DefaultTabBarClass, DefaultTheme, SurfaceTone, TextMeasureCache};
    use ctk_scene::{Size, TextMeasurer};

    #[test]
    fn dock_tab_scroll_reveals_clipped_tabs_and_uses_the_painted_strip() {
        let allocation = DockTabAllocation {
            clip: Rect::new(10., 20., 100., 36.),
            tabs: vec![Rect::new(10., 20., 70., 36.), Rect::new(80., 20., 70., 36.),
                Rect::new(150., 20., 120., 36.)],
            grip: Rect::new(110., 20., 22., 36.),
            scroll_max: 160., scroll_offset: 0.,
        }.translated([40., 50.]);
        let inside = [65., 90.];
        assert_eq!(allocation.scroll_by(inside, 0., [20., 90.]), Some(20.));
        assert_eq!(allocation.scroll_by(inside, 20., [0.001, 30.]), Some(50.));
        assert_eq!(allocation.scroll_by(inside, 50., [0., 0.001]), Some(50.));
        assert_eq!(allocation.scroll_by(inside, 50., [1000., 0.]), Some(160.));
        assert_eq!(allocation.scroll_by([160., 90.], 50., [30., 0.]), None);
        assert_eq!(allocation.reveal_offset(1, 20.), Some(40.));
        assert_eq!(allocation.reveal_offset(0, 40.), Some(0.));
        assert_eq!(allocation.reveal_offset(2, 0.), Some(140.));
        assert_eq!(allocation.visible_tab(1), Some(Rect::new(120., 70., 30., 36.)));
    }

    #[test]
    fn tab_bar_resolves_all_five_interaction_states_and_measures_text() {
        let theme = DefaultTheme::dark();
        let rest = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::NONE);
        let hover = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::HOVER);
        let pressed = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::PRESSED);
        let focused = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::FOCUS_VISIBLE);
        let selected = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::SELECTED);
        let disabled = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::DISABLED);

        assert_ne!(hover.tab_fill, rest.tab_fill);
        assert_ne!(pressed.tab_fill, hover.tab_fill);
        assert!(focused.focus_ring.is_some());
        assert_ne!(selected.tab_fill, rest.tab_fill);
        assert_ne!(disabled.text_color, rest.text_color);

        struct StubMeasurer;
        impl TextMeasurer for StubMeasurer {
            fn measure(&mut self, text: &str, font_size: f32, _: f32, _: Option<f32>) -> Size {
                Size::new(text.len() as f32 * 8.0, font_size)
            }
        }
        let mut measurer = StubMeasurer;
        let mut cache = TextMeasureCache::new();
        let mut bctx = BuildMeasureCtx::new(&mut measurer, &mut cache);
        let widths = TabBar::<DefaultTabBarClass, _>::measured_widths(
            &["Layers", "Brushes"],
            rest.text,
            8.0,
            40.0,
            &mut bctx,
        );
        assert_eq!(widths, vec![64.0, 72.0]);

        let mut builder: SubtreeBuilder<(), ()> =
            SubtreeBuilder::new([240.0, 40.0], 1.0, false, crate::InteractionSnapshot::empty());
        TabBar {
            class: DefaultTabBarClass::Equal,
            rect: Rect::new(0.0, 0.0, 240.0, 28.0),
            top_radii: Radii::new(8.0, 8.0, 0.0, 0.0),
            labels: &["Layers", "Brushes"],
            active_idx: Some(0),
        }
        .paint(&mut PaintCtx::from_builder(&mut builder), &theme);
        assert!(!builder.list.commands.is_empty());
    }

    #[test]
    fn dock_tab_bar_emits_18px_top_corners_6px_concave_feet_grip_icon_and_no_border() {
        use ctk_scene::DrawCmd;

        let theme = DefaultTheme::dark();
        let items = [
            DockTabItem {
                natural_w: 84.0,
                label: "Color",
                icon: "color-symbolic",
                icon_size: 16.0,
                active: false,
                show_icon: true,
                show_name: true,
                hover_bottom: [0, 6],
                preview_dx: 0.0,
                dragged_x_w: None,
            },
            DockTabItem {
                natural_w: 92.0,
                label: "Layers",
                icon: "layers-symbolic",
                icon_size: 16.0,
                active: true,
                show_icon: true,
                show_name: true,
                hover_bottom: [0, 0],
                preview_dx: 0.0,
                dragged_x_w: None,
            },
            DockTabItem {
                natural_w: 88.0,
                label: "Brushes",
                icon: "brushes-symbolic",
                icon_size: 16.0,
                active: false,
                show_icon: true,
                show_name: true,
                hover_bottom: [6, 0],
                preview_dx: 0.0,
                dragged_x_w: None,
            },
        ];
        let snap = crate::InteractionSnapshot {
            hovered: Some((0u32, 0u32)),
            ..crate::InteractionSnapshot::empty()
        };
        let mut builder: SubtreeBuilder<u32, u32> = SubtreeBuilder::new([320.0, 36.0], 1.0, false, snap);
        let allocation = DockTabBar {
            class: DefaultTabBarClass::Dock,
            rect: Rect::new(0.0, 0.0, 320.0, 36.0),
            radii: Radii::uniform(18.0),
            top_radius: 18.0,
            foot_radius: TAB_FOOT_RADIUS,
            grip_size: [20.0, 24.0],
            grip_icon: DockGripIcon { name: "layer-grip-symbolic", size: 16., offset: 0. },
            grip_color: Some(Color::rgba(1.0, 1.0, 1.0, 0.65)),
            glass_mode: Some(GlassMode::StillContentBlur), include_in_backdrops: false,
            dragging: false,
            scroll_offset: 0.0,
            items: &items,
            focus_nodes: &[],
        }
        .paint(&mut PaintCtx::from_builder(&mut builder), &theme, |i| i as u32, 98u32, 99u32);
        let grip_r = allocation.grip;

        assert_eq!(allocation.tabs.len(), 3);
        assert_eq!(allocation.visible_tab(0).unwrap().width, 84.0);
        assert_eq!(allocation.visible_tab(1).unwrap().width, 92.0);
        assert_eq!(allocation.visible_tab(2).unwrap().width, 88.0);
        assert_eq!(grip_r, Rect::new(300.0, 6.0, 20.0, 24.0));

        let active_glass = builder.list.commands.iter().find_map(|c| match *c {
            DrawCmd::GlassPanel { rect, radii, border_width, .. }
                if (rect.x - 84.0).abs() < 0.5 && (rect.width - 92.0).abs() < 0.5 =>
            {
                Some((radii, border_width))
            }
            _ => None,
        });
        let (active_radii, active_bw) = active_glass.expect("active tab glass panel");
        assert_eq!(active_radii.0, [18.0, 18.0, 0.0, 0.0]);
        assert_eq!(active_bw, 0.0);

        let left_foot = builder.list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::ConcaveFillet { rect, radii, border_width, .. }
                if (rect.x - 78.0).abs() < 0.5
                    && (rect.y - 30.0).abs() < 0.5
                    && (rect.width - 6.0).abs() < 0.5
                    && (rect.height - 6.0).abs() < 0.5
                    && radii.0 == [6.0, 0.0, 0.0, 0.0]
                    && border_width == 0.0
        ));
        let right_foot = builder.list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::ConcaveFillet { rect, radii, border_width, .. }
                if (rect.x - 176.0).abs() < 0.5
                    && (rect.y - 30.0).abs() < 0.5
                    && (rect.width - 6.0).abs() < 0.5
                    && (rect.height - 6.0).abs() < 0.5
                    && radii.0 == [0.0, 6.0, 0.0, 0.0]
                    && border_width == 0.0
        ));
        assert!(left_foot, "expected 6x6 left concave glass foot");
        assert!(right_foot, "expected 6x6 right concave glass foot");

        let hovered_inactive = builder.list.commands.iter().any(|c| matches!(
            *c,
            DrawCmd::QuadSdf { rect, radii, fill, .. }
                if (rect.x - 0.0).abs() < 0.5 && (rect.width - 84.0).abs() < 0.5 && fill[3] > 0.0 && radii.0[2] == 6.0
        ));
        assert!(hovered_inactive, "hovered inactive tab must paint hover fill with hover_bottom radius");

        let grip_icon = builder.list.commands.iter().find_map(|c| match *c {
            DrawCmd::Icon { rect, icon, tint, .. } if icon.as_str() == "layer-grip-symbolic" => Some((rect, tint)),
            _ => None,
        });
        let (grip_icon_r, grip_tint) = grip_icon.expect("layer-grip-symbolic icon in end slot");
        assert_eq!(grip_icon_r.width, 16.0);
        assert_eq!(grip_icon_r.height, 16.0);
        assert!(grip_icon_r.x >= 300.0);
        assert!((grip_tint[3] - 0.65).abs() < 0.01);

        let subtree = builder.finish_owned(1, 0u32);
        let mut assembly = crate::SceneAssembly::new(ctk_scene::TransformTree::new(), [320.0, 36.0], 1.0, 0.0);
        subtree.splice_into([0.0, 0.0], false, true, &mut assembly.splice_target(), |_| 0u32);
        let pt = [grip_r.x + grip_r.width * 0.5, grip_r.y + grip_r.height * 0.5];
        assert_eq!(assembly.hits.hit_test(pt).map(|(_, t, _)| *t), Some(99));
        assert_eq!(assembly.hits.cursor_at(pt, &[]), Some(CursorIcon::Grab));
        let empty_strip = [grip_r.x - 1.0, pt[1]];
        assert_eq!(assembly.hits.hit_test(empty_strip).map(|(_, t, _)| *t), Some(98));
        assert_eq!(assembly.hits.cursor_at(empty_strip, &[]), Some(CursorIcon::Grab));
    }

    #[test]
    fn a_contrast_strip_lays_the_selected_tab_and_its_feet_over_one_band() {
        use crate::style::TabBarStyle;
        use ctk_scene::{ContrastSide, ContrastStep, DrawCmd, GlassContrast, StepDirection, StepMode};

        struct ContrastTabs(DefaultTheme);
        impl TabBarCatalog for ContrastTabs {
            type Class = DefaultTabBarClass;
            fn tab_bar_style(&self, class: DefaultTabBarClass, tone: SurfaceTone, state: Interaction) -> TabBarStyle {
                let rule = |ink| GlassContrast { ink, side: ContrastSide::Lighter, gap: 0.32, floor: 0.32, headroom: 0.0, chroma_falloff: 0.6, chroma_cut: 0.0, step: None };
                let panel = GlassContrast { step: Some(ContrastStep { magnitude: 0.16, prefer: StepDirection::AwayFromInk, mode: StepMode::Fixed }), ..rule(0.3) };
                TabBarStyle {
                    strip_contrast: Some(ContrastFill { rule: rule(0.3), fallback: Color::rgba(0.8, 0.8, 0.8, 1.0) }),
                    tab_contrast: Some(ContrastFill { rule: rule(0.4), fallback: Color::rgba(0.7, 0.7, 0.7, 1.0) }),
                    selected_contrast: Some(ContrastFill { rule: panel, fallback: Color::rgba(0.9, 0.9, 0.9, 1.0) }),
                    ..self.0.tab_bar_style(class, tone, state)
                }
            }
        }
        let theme = ContrastTabs(DefaultTheme::dark());
        let strip = theme.tab_bar_style(DefaultTabBarClass::Dock, SurfaceTone::Opaque, Interaction::NONE);
        let (band, hover, panel) = (strip.strip_contrast.unwrap(), strip.tab_contrast.unwrap(), strip.selected_contrast.unwrap());
        let item = |label, natural_w, active, hover_bottom| DockTabItem {
            natural_w, label, icon: "layers-symbolic", icon_size: 16.0, active, show_icon: true, show_name: true,
            hover_bottom, preview_dx: 0.0, dragged_x_w: None,
        };
        let items = [item("Layers", 92.0, true, [0, 0]), item("Color", 84.0, false, [6, 0]), item("Brushes", 88.0, false, [-6, 0])];
        let paint = |glass_mode, scroll_offset| {
            let snap = crate::InteractionSnapshot { hovered: Some((0u32, 2u32)), ..crate::InteractionSnapshot::empty() };
            let mut builder: SubtreeBuilder<u32, u32> = SubtreeBuilder::new([200.0, 36.0], 1.0, false, snap);
            DockTabBar {
                class: DefaultTabBarClass::Dock, rect: Rect::new(0.0, 0.0, 200.0, 36.0), radii: Radii::uniform(18.0),
                top_radius: 18.0, foot_radius: TAB_FOOT_RADIUS, grip_size: [20.0, 24.0],
                grip_icon: DockGripIcon { name: "layer-grip-symbolic", size: 16., offset: 0. },
                grip_color: None, glass_mode: Some(glass_mode), include_in_backdrops: true, dragging: false,
                scroll_offset, items: &items, focus_nodes: &[],
            }
            .paint(&mut PaintCtx::from_builder(&mut builder), &theme, |i| i as u32, 98u32, 99u32);
            builder
        };
        let glass = |builder: &SubtreeBuilder<u32, u32>| -> Vec<_> {
            builder.list.commands.iter().filter_map(|cmd| match *cmd {
                DrawCmd::GlassPanel { rect, radii, mode, contrast, .. } => Some((rect, radii, mode, contrast)),
                _ => None,
            }).collect()
        };

        let still = paint(GlassMode::StillContentBlur, 0.0);
        let top = Radii::new(18.0, 18.0, 0.0, 0.0);
        let face = (Rect::new(0.0, 0.0, 92.0, 37.0), top);
        let foot = (Rect::new(91.0, 30.0, 7.0, 7.0), Radii::new(0.0, -6.0, 0.0, 0.0));
        let trimmed_band = (Rect::new(18.0, 0.0, 182.0, 36.0), Radii::new(0.0, 18.0, 0.0, 0.0));
        let backdrops: Vec<_> = still.still_backdrops.iter().map(|b| (b.rect, b.radii, b.contrast)).collect();
        assert_eq!(backdrops, [
            (trimmed_band.0, trimmed_band.1, Some(band.rule)),
            (face.0, face.1, Some(panel.rule)),
            (foot.0, foot.1, Some(panel.rule)),
        ], "the band starts inside the flush selected tab, and the tab and its foot reach one unit into their neighbours");
        assert_eq!(glass(&still)[..3], [
            (trimmed_band.0, trimmed_band.1, GlassMode::StillContentBlur, Some(band.rule)),
            (face.0, face.1, GlassMode::StillContentBlur, Some(panel.rule)),
            (foot.0, foot.1, GlassMode::StillContentBlur, Some(panel.rule)),
        ]);
        assert!(glass(&still).iter().any(|g| g.0.x == 176.0 && g.2 == GlassMode::MovingOwnsBlur && g.3 == Some(hover.rule)), "the hovered tab is glass");
        assert!(glass(&still).iter().any(|g| (g.0, g.1, g.3) == (Rect::new(170.0, 30.0, 7.0, 6.0), Radii::new(-6.0, 0.0, 0.0, 0.0), Some(hover.rule))),
            "the hovered tab keeps its concave foot");
        assert!(!still.list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::ConcaveFillet { .. })));
        assert!(!still.list.commands.iter().any(|cmd| matches!(*cmd, DrawCmd::QuadSdf { rect, fill, .. } if rect.x == 176.0 && fill[3] > 0.0)),
            "the hover is glass, not a tint");

        let selected_at = |scroll| paint(GlassMode::StillContentBlur, scroll).still_backdrops.iter()
            .filter(|b| b.contrast == Some(panel.rule)).map(|b| (b.rect, b.radii)).next();
        assert_eq!(selected_at(1.0), Some((Rect::new(0.0, 0.0, 91.0, 37.0), top)), "a one-unit scroll keeps the selected tab");
        assert_eq!(selected_at(84.0), None, "a sliver narrower than the strip's corner cannot stay inside it, so the band shows there");
        assert_eq!(selected_at(74.0), Some((Rect::new(0.0, 0.0, 18.0, 37.0), Radii::new(18.0, 0.0, 0.0, 0.0))),
            "a partly scrolled selected tab keeps the strip's corner and gives up its own");
        assert_eq!(selected_glass_parts(Rect::new(0.0, 0.0, 200.0, 36.0), [18.0; 2], Rect::new(0.5, 0.0, 36.0, 36.0), 6.0, 6.0)[1].0,
            Rect::new(0.0, 0.0, 36.5, 37.0), "a selected tab within half a unit of the strip's end reaches it");

        let elevated = paint(GlassMode::ElevatedBlur, 0.0);
        assert!(elevated.list.commands.iter().all(|cmd| !matches!(cmd, DrawCmd::GlassPanel { contrast: Some(_), .. })),
            "glass over other panels keeps the plain strip");
        assert!(elevated.list.commands.iter().any(|cmd| matches!(*cmd, DrawCmd::QuadSdf { rect, fill, .. } if rect.x == 176.0 && fill[3] > 0.0)));
    }

    #[test]
    fn sliding_neighbour_paints_only_outside_the_held_tab() {
        let items = [("Properties", 200., None), ("Layers", 76., Some((60., 76.)))]
            .map(|(label, natural_w, dragged_x_w)| DockTabItem {
                natural_w, label, icon: "layers-symbolic", icon_size: 16., active: dragged_x_w.is_some(),
                show_icon: true, show_name: true, hover_bottom: [0; 2], preview_dx: 0., dragged_x_w,
            });
        let theme = DefaultTheme::dark();
        let mut builder = SubtreeBuilder::<u32, u32>::new([300., 36.], 1., false, crate::InteractionSnapshot::empty());
        let strip = Rect::new(0., 0., 300., 36.);
        let allocation = DockTabBar {
            class: DefaultTabBarClass::Dock, rect: strip, radii: Radii::uniform(18.),
            top_radius: 18., foot_radius: TAB_FOOT_RADIUS, grip_size: [20., 24.],
            grip_icon: DockGripIcon { name: "layer-grip-symbolic", size: 16., offset: 0. },
            grip_color: None, glass_mode: None, include_in_backdrops: false, dragging: true, scroll_offset: 0., items: &items, focus_nodes: &[],
        }.paint(&mut PaintCtx::from_builder(&mut builder), &theme, |i| i as u32, 98, 99);
        let xf = ctk_scene::TransformTree::new();
        let visible = |label: &str, x| builder.list.commands.iter().any(|cmd| {
            let ctk_scene::DrawCmd::TextRun(run) = cmd else { return false };
            if run.text.as_ref() != label { return false; }
            let clip = run.clip.and_then(|id| builder.clips.resolved(id, &xf)).map_or(strip, |c| c.0);
            run.rect.intersect(clip).contains([x, 18.])
        });
        assert!(visible("Properties", 45.) && visible("Properties", 145.));
        assert!(!visible("Properties", 110.), "neighbour label bleeds through the held tab");
        assert!(visible("Layers", 110.));
        assert_eq!(allocation.visible_tab(1).unwrap().x, 200., "reordering keeps its original slots");
    }

    #[test]
    fn dock_tab_bar_clips_overflow_without_squishing_and_springs_its_slide() {
        let theme = DefaultTheme::dark();
        let items = [
            DockTabItem {
                natural_w: 110.0,
                label: "Layers",
                icon: "layers-symbolic",
                icon_size: 16.0,
                active: true,
                show_icon: true,
                show_name: true,
                hover_bottom: [0, 0],
                preview_dx: 0.0,
                dragged_x_w: None,
            },
            DockTabItem {
                natural_w: 110.0,
                label: "Adjustments",
                icon: "adjustments-symbolic",
                icon_size: 16.0,
                active: false,
                show_icon: true,
                show_name: true,
                hover_bottom: [0, 0],
                preview_dx: 0.0,
                dragged_x_w: None,
            },
        ];
        let mut builder: SubtreeBuilder<u32, u32> =
            SubtreeBuilder::new([160.0, 36.0], 1.0, false, crate::InteractionSnapshot::empty());
        let allocation = DockTabBar {
            class: DefaultTabBarClass::Dock,
            rect: Rect::new(0.0, 0.0, 160.0, 36.0),
            radii: Radii::uniform(18.0),
            top_radius: 18.0,
            foot_radius: TAB_FOOT_RADIUS,
            grip_size: [20.0, 24.0],
            grip_icon: DockGripIcon { name: "layer-grip-symbolic", size: 16., offset: 0. },
            grip_color: None,
            glass_mode: None, include_in_backdrops: false,
            dragging: true,
            scroll_offset: 0.0,
            items: &items,
            focus_nodes: &[],
        }
        .paint(&mut PaintCtx::from_builder(&mut builder), &theme, |i| i as u32, 98u32, 99u32);
        let grip_r = allocation.grip;

        assert_eq!(allocation.visible_tab(0).unwrap().width, 110.0);
        assert_eq!(allocation.visible_tab(1).unwrap().max_x(), 140.0);
        assert_eq!(grip_r, Rect::new(140.0, 6.0, 20.0, 24.0));
        let subtree = builder.finish_owned(1, 0u32);
        let mut assembly = crate::SceneAssembly::new(ctk_scene::TransformTree::new(), [160.0, 36.0], 1.0, 0.0);
        subtree.splice_into([0.0, 0.0], false, true, &mut assembly.splice_target(), |_| 0u32);
        let pt = [grip_r.x + grip_r.width * 0.5, grip_r.y + grip_r.height * 0.5];
        assert_eq!(assembly.hits.hit_test(pt).map(|(_, t, _)| *t), Some(99));
        assert_eq!(assembly.hits.cursor_at(pt, &[]), Some(CursorIcon::Grabbing));

        let slide = crate::style::MotionTokens::DEFAULT.tab_slide();
        let duration_ns = slide.duration.as_nanos() as u64;
        let mut slides = TabSlideTracker::new();
        slides.set_target(1u32, 80.0, 1_000_000, false, slide);
        assert!(slides.is_active(1_000_000));
        let mid = slides.sample(&1u32, 0.0, 1_000_000 + duration_ns / 4);
        assert!(mid > 40.0 && mid < 80.0, "the slide eases toward its slot, got {mid}");
        slides.set_target(1u32, 120.0, 1_000_000 + duration_ns / 4, false, slide);
        assert!((slides.sample(&1u32, 0.0, 1_000_000 + duration_ns / 4) - mid).abs() < 1e-3, "a new slot keeps the slide's position");
        let late = 1_000_000 + duration_ns / 4 + duration_ns;
        assert_eq!((slides.sample(&1u32, 0.0, late), slides.is_active(late)), (120.0, false));

        let mut reduced = TabSlideTracker::new();
        reduced.set_target(1u32, 80.0, 1_000_000, true, slide);
        assert!(!reduced.is_active(1_000_000));
        assert_eq!(reduced.sample(&1u32, 0.0, 1_000_000), 80.0);
    }
}
