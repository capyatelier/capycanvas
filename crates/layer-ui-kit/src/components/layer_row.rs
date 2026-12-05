use ctk::{Border, Flex, InlineEditorGeometry, Interaction, Main, PaintCtx, Span, TextInputView, place};
use ctk_scene::{Color, Edges, FillStyle, IconId, Radii, Rect, ShapeKind, StrokeAlign, TextAlign, TextTruncate};
use layer_ui::LayerFooterButton;

use crate::CapyMetrics;
use crate::metrics::layers as lm;
use crate::theme::{CapyClass, CapyTheme};

pub const LAYER_THUMB_SIZE: f32 = 28.0;
pub const LAYER_THUMB_RADIUS: f32 = 15.0 * 0.54;
pub const LAYER_TYPE_BADGE_SIZE: f32 = 14.0;
pub const LAYER_TYPE_BADGE_ICON: f32 = 12.0;
pub const LAYER_SWIPE_RETURN_NS: u64 = 150_000_000;
pub const LAYER_SWIPE_SNAP_FRACTION: f32 = 0.4;
pub const LAYER_SWIPE_RIGHT_THRESHOLD: f32 = 56.0;
pub const LAYER_SWIPE_RIGHT_OVERSCROLL: f32 = 24.0;
pub const LAYER_DROP_INTO_LO: f32 = 0.25;
pub const LAYER_DROP_INTO_HI: f32 = 0.75;
pub const LAYER_ROW_PAD_X: f32 = 6.0;
pub const LAYER_ROW_COL_GAP: f32 = 4.0;
pub const LAYER_VIS_COL_WIDTH: f32 = 22.0;
pub const LAYER_SEL_COL_WIDTH: f32 = 20.0;
pub const LAYER_LINK_COL_WIDTH: f32 = 16.0;
pub const LAYER_TRAIL_COL_WIDTH: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerIconTone {
    Active,
    Dim,
    Accent,
    Subtle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerSwipeTone {
    Lock,
    Duplicate,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerDropKind {
    Above,
    Below,
    Into,
    Attach,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerConnectionKind {
    Clip,
    Effect,
}

pub struct LayerThumbSpec<'a> {
    pub rect: Rect,
    pub texture_id: Option<u64>,
    pub fill_color: Option<[f32; 4]>,
    pub fallback_icon: Option<&'a str>,
    pub editing: bool,
    pub type_badge_icon: Option<&'a str>,
    pub pass_through_icon: Option<&'a str>,
    pub state: Interaction,
}

#[derive(Clone, Copy, Debug)]
pub struct SwipeReturn {
    pub from: f32,
    pub to: f32,
    pub start_ns: u64,
}

impl SwipeReturn {
    pub fn eval(self, now_ns: u64) -> (f32, bool) {
        let elapsed = now_ns.saturating_sub(self.start_ns);
        if elapsed >= LAYER_SWIPE_RETURN_NS {
            return (self.to, true);
        }
        let t = elapsed as f32 / LAYER_SWIPE_RETURN_NS as f32;
        let inv = 1.0 - t;
        let eased = 1.0 - inv * inv * inv;
        (self.from + (self.to - self.from) * eased, false)
    }
}

pub fn layer_depth_indent(depth: u32) -> f32 {
    (depth as f32 * lm::DEPTH_STEP).min(lm::DEPTH_MAX)
}

pub fn layer_row_thumb_x(row_x: f32, depth: u32, m: &CapyMetrics) -> f32 {
    row_x + m.spacing.pad_compact + lm::ACTION_BTN_SIZE * 2.0 + m.spacing.xs * 3.0 + layer_depth_indent(depth)
}

pub fn resolve_layer_drop_kind(is_group: bool, has_paper: bool, fraction: f32, on_thumb: bool) -> LayerDropKind {
    if on_thumb && !has_paper {
        LayerDropKind::Attach
    } else if is_group && (LAYER_DROP_INTO_LO..=LAYER_DROP_INTO_HI).contains(&fraction) {
        LayerDropKind::Into
    } else if fraction < 0.5 {
        LayerDropKind::Above
    } else {
        LayerDropKind::Below
    }
}

pub fn layer_footer_button_icon(button: LayerFooterButton) -> &'static str {
    use LayerFooterButton as B;
    match button {
        B::NewLayer => "layer-add-layer-symbolic",
        B::NewVectorLayer => "layer-add-vector-layer-symbolic",
        B::NewGroup => "layer-folder-symbolic",
        B::NewSelectionLayer => "layer-selection-brush-symbolic",
        B::AddMask => "layer-mask-symbolic",
        B::AddFilter => "layer-add-filter-symbolic",
        B::ImportImage => "layer-image-symbolic",
        B::Delete => "layer-delete-symbolic",
    }
}

pub fn layer_swipe_visual(id: &str) -> (LayerSwipeTone, &'static str) {
    match id {
        "delete" => (LayerSwipeTone::Delete, "layer-delete-symbolic"),
        "duplicate" => (LayerSwipeTone::Duplicate, "layer-duplicate-symbolic"),
        _ => (LayerSwipeTone::Lock, "layer-lock-symbolic"),
    }
}

pub fn layer_swipe_action_rect(row_r: Rect, count: usize, idx: usize) -> Rect {
    let tray_x = row_r.max_x() - count as f32 * lm::SWIPE_ACTION_WIDTH;
    Rect::new(tray_x + idx as f32 * lm::SWIPE_ACTION_WIDTH, row_r.y, lm::SWIPE_ACTION_WIDTH, row_r.height)
}

pub fn layer_rename_box_rect(row_r: Rect, label_r: Rect, m: &CapyMetrics) -> Rect {
    let bh = lm::RENAME_BOX_HEIGHT.min(row_r.height - m.spacing.sm).max(lm::RENAME_BOX_MIN_HEIGHT);
    Rect::new(label_r.x, row_r.y + (row_r.height - bh) * 0.5, label_r.width, bh)
}

pub fn layer_row_subtitle(
    renaming: bool,
    opacity_override: Option<f32>,
    description: &str,
) -> Option<String> {
    if renaming { None }
    else if let Some(ov) = opacity_override { Some(format!("{}%", (ov * 100.0).round() as i32)) }
    else if !description.is_empty() { Some(description.to_owned()) }
    else { None }
}

pub struct LayerHeaderSlots {
    pub blend: Rect,
    pub slider: Rect,
    pub toggles: [Rect; 4],
    pub toggle_icon_size: f32,
}

impl LayerHeaderSlots {
    pub fn compute(rect: Rect, m: &CapyMetrics) -> Self {
        let blend_w = ((rect.width - m.spacing.md) * 0.5).clamp(lm::BLEND_MIN_WIDTH, lm::BLEND_MAX_WIDTH);
        let blend = place(rect, Span::start(0.0, blend_w), Span::start(1.0, lm::HEADER_ROW1_HEIGHT - 2.0));
        let sx = blend.max_x() + m.spacing.md;
        let slider = Rect::new(sx, blend.y, (rect.max_x() - sx).max(lm::OPACITY_SLIDER_MIN_WIDTH), blend.height);
        let row2_y = rect.y + lm::HEADER_ROW1_HEIGHT + lm::HEADER_ROW2_GAP;
        let btn_sz = (rect.max_y() - row2_y).clamp(lm::TOGGLE_MIN_SIZE, lm::TOGGLE_MAX_SIZE);
        let row2 = (0..4).fold(Flex::row().gap(m.spacing.xs).overflow(0.5), |f, _| f.slot(Main::Fixed(btn_sz), Span::FILL));
        let mut toggles = [Rect::ZERO; 4];
        for (i, r) in row2.place(Rect::new(rect.x, row2_y, rect.width, btn_sz)) { toggles[i] = r; }
        let toggle_icon_size = m.icon.md.min(btn_sz - m.spacing.md).max(m.icon.xs);
        Self { blend, slider, toggles, toggle_icon_size }
    }
}

pub struct LayerFooterSlots {
    pub buttons: Vec<(Rect, Rect)>,
    pub more: (Rect, Rect),
}

impl LayerFooterSlots {
    pub fn compute(rect: Rect, count: usize, m: &CapyMetrics) -> Self {
        let gap = m.spacing.xs;
        let btn_sz = lm::ACTION_BTN_SIZE.min(rect.height).max(lm::FOOTER_BTN_MIN_SIZE);
        let icon_span = Span::Center { size: m.icon.md };
        let more_r = place(rect, Span::End { inset: 0.0, size: btn_sz }, Span::Center { size: btn_sz });
        let row = (0..count).fold(Flex::row().gap(gap).overflow(0.5), |f, _| f.slot(Main::Fixed(btn_sz), Span::Center { size: btn_sz }));
        let bounds = place(rect, Span::Fill { before: 0.0, after: btn_sz + gap, min: 0.0 }, Span::FILL);
        let buttons = row.place(bounds).map(|(_, r)| (r, place(r, icon_span, icon_span))).collect();
        Self { buttons, more: (more_r, place(more_r, icon_span, icon_span)) }
    }
}

pub fn layer_connection_span(
    kind: LayerConnectionKind,
    list_y: f32,
    stride: f32,
    row_h: f32,
    a: usize,
    b: usize,
) -> (f32, f32) {
    let inset = (row_h - LAYER_THUMB_SIZE) * 0.5;
    match kind {
        LayerConnectionKind::Clip => (
            list_y + a as f32 * stride + inset,
            list_y + b as f32 * stride + inset + LAYER_THUMB_SIZE,
        ),
        LayerConnectionKind::Effect => (
            list_y + a as f32 * stride + inset + LAYER_THUMB_SIZE,
            list_y + b as f32 * stride + inset,
        ),
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LayerRowSlots {
    pub eye: Rect,
    pub sel: Rect,
    pub thumb: Rect,
    pub load: Option<Rect>,
    pub mask: Option<(Rect, Rect)>,
    pub paper: Option<Rect>,
    pub label: Rect,
    pub lock: Rect,
    pub grip: Option<Rect>,
}

impl LayerRowSlots {
    pub fn compute(
        row_r: Rect,
        depth: u32,
        selection_layer: bool,
        has_mask: bool,
        has_paper: bool,
        can_drop_below: bool,
        m: &CapyMetrics,
    ) -> Self {
        let (sp, ic) = (m.spacing, m.icon);
        let sq = |size| Span::Center { size };
        let btn = (Main::Fixed(lm::ACTION_BTN_SIZE), sq(lm::ACTION_BTN_SIZE));
        let mut slots = Flex::row()
            .slot_after(sp.xs, btn.0, btn.1)
            .slot_after(sp.xs, btn.0, btn.1)
            .slot_after(sp.xs + layer_depth_indent(depth), Main::Fixed(LAYER_THUMB_SIZE), sq(LAYER_THUMB_SIZE));
        let mut trail = sp.sm;
        if selection_layer {
            slots = slots.slot_after(trail, btn.0, btn.1);
            trail = sp.xs;
        }
        if has_mask {
            slots = slots
                .slot_after(trail, Main::Fixed(ic.sm), sq(ic.xl))
                .slot_after(sp.xs, Main::Fixed(LAYER_THUMB_SIZE), sq(LAYER_THUMB_SIZE));
            trail = sp.sm;
        }
        if has_paper {
            slots = slots.slot_after(trail, Main::Fixed(LAYER_THUMB_SIZE), sq(LAYER_THUMB_SIZE));
            trail = sp.sm;
        }
        slots = slots
            .slot_after(trail + sp.xs, Main::Fill { min: lm::LABEL_MIN_WIDTH }, Span::FILL)
            .slot_after(sp.sm, Main::Fixed(ic.chevron), sq(ic.chevron));
        if can_drop_below {
            slots = slots.slot_after(sp.sm, Main::Fixed(ic.md), sq(ic.md));
        }
        let inner = place(row_r, Span::inset(sp.pad_compact, 0.0), Span::FILL);
        let mut rects = slots.place(inner).map(|(_, r)| r);
        let mut next = || rects.next().unwrap_or(Rect::ZERO);
        Self {
            eye: next(),
            sel: next(),
            thumb: next(),
            load: selection_layer.then(&mut next),
            mask: has_mask.then(|| (next(), next())),
            paper: has_paper.then(&mut next),
            label: next(),
            lock: next(),
            grip: can_drop_below.then(&mut next),
        }
    }
}

fn mix_opaque(base: Color, tint: Color, t: f32) -> Color {
    let mut out = base;
    let inv = 1.0 - t;
    out.0[0] = base.0[0] * inv + tint.0[0] * t;
    out.0[1] = base.0[1] * inv + tint.0[1] * t;
    out.0[2] = base.0[2] * inv + tint.0[2] * t;
    out.0[3] = 1.0;
    out
}

fn rgba_from_slice(base: Color, rgba: [f32; 4]) -> Color {
    let mut out = base;
    out.0 = rgba;
    out
}

pub fn paint_layer_row_frame<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    dragging: bool,
    state: Interaction,
) {
    let c = &theme.palette;
    let fill = if state.contains(Interaction::SELECTED) {
        theme.state_tint(c.selection, state, 0.025, 0.04)
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.10)
    } else if state.contains(Interaction::HOVER) {
        c.text.with_alpha(0.05)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(if dragging { fill.with_alpha(fill.0[3] * 0.7) } else { fill })
            .radii(Radii::ZERO)
            .finish();
    }
    if dragging {
        ctx.declare(rect)
            .radii(Radii::ZERO)
            .stroke(c.accent.with_alpha(0.7), 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    }
}

pub fn paint_layer_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    spec: &LayerThumbSpec<'_>,
) {
    let c = &theme.palette;
    let radii = Radii::uniform(LAYER_THUMB_RADIUS);
    if let Some(icon) = spec.fallback_icon && spec.texture_id.is_none() && spec.fill_color.is_none() {
        ctx.declare(spec.rect)
            .icon_id(IconId::intern(icon), c.text, Some(theme.metrics.icon.xl))
            .finish();
    } else {
        let border = Border::new(c.text.with_alpha(0.10), 1.0);
        ctx.declare(spec.rect)
            .fill_style(FillStyle::checker(4.0, c.checker_light.0, c.checker_dark.0))
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .border(border)
            .finish();
        if let Some(tex) = spec.texture_id {
            let inset = spec.rect.inset(Edges::all(1.0));
            if !inset.is_empty() {
                ctx.with_clip(inset, Radii::uniform((LAYER_THUMB_RADIUS - 1.0).max(0.0)), |ctx| {
                    ctx.declare(inset)
                        .image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE)
                        .finish();
                });
            }
        } else if let Some(rgba) = spec.fill_color {
            let inset = spec.rect.inset(Edges::all(1.0));
            if !inset.is_empty() {
                ctx.declare(inset)
                    .fill(rgba_from_slice(c.text, rgba))
                    .radii(Radii::uniform((LAYER_THUMB_RADIUS - 1.0).max(0.0)))
                    .shape(ShapeKind::Squircle)
                    .finish();
            }
        }
    }
    if spec.editing {
        ctx.declare(spec.rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .stroke(c.accent, 3.0, -2.0, StrokeAlign::Outside)
            .finish();
    } else if spec.state.contains(Interaction::PRESSED) {
        ctx.declare(spec.rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .stroke(c.text.with_alpha(0.35), 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    } else if spec.state.contains(Interaction::HOVER) {
        ctx.declare(spec.rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .stroke(c.text.with_alpha(0.22), 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    }
    if let Some(icon) = spec.type_badge_icon {
        let badge = Rect::new(
            spec.rect.max_x() - LAYER_TYPE_BADGE_SIZE,
            spec.rect.max_y() - LAYER_TYPE_BADGE_SIZE,
            LAYER_TYPE_BADGE_SIZE,
            LAYER_TYPE_BADGE_SIZE,
        );
        ctx.declare(badge)
            .fill(c.text_input_fill)
            .radii(Radii::uniform(2.0))
            .finish();
        ctx.declare(badge.inset(Edges::all(1.0)))
            .icon_id(IconId::intern(icon), c.text, Some(LAYER_TYPE_BADGE_ICON))
            .finish();
    }
    if let Some(icon) = spec.pass_through_icon {
        let badge = Rect::new(
            spec.rect.x,
            spec.rect.max_y() - LAYER_TYPE_BADGE_SIZE,
            LAYER_TYPE_BADGE_SIZE,
            LAYER_TYPE_BADGE_SIZE,
        );
        ctx.declare(badge)
            .fill(c.text_input_fill)
            .radii(Radii::uniform(2.0))
            .finish();
        ctx.declare(badge.inset(Edges::all(1.0)))
            .icon_id(IconId::intern(icon), c.accent, Some(LAYER_TYPE_BADGE_ICON))
            .finish();
    }
}

pub fn paint_layer_mask_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    texture_id: Option<u64>,
    editing: bool,
    disabled: bool,
    state: Interaction,
) {
    let c = &theme.palette;
    let radii = Radii::uniform(LAYER_THUMB_RADIUS);
    ctx.declare(rect)
        .fill_style(FillStyle::checker(4.0, c.checker_light.0, c.checker_dark.0))
        .radii(radii)
        .shape(ShapeKind::Squircle)
        .border(Border::new(c.text.with_alpha(0.10), 1.0))
        .finish();
    let inset = rect.inset(Edges::all(1.0));
    if !inset.is_empty() {
        if let Some(tex) = texture_id {
            let tint = if disabled { Color::WHITE.with_alpha(0.45) } else { Color::WHITE };
            ctx.with_clip(inset, Radii::uniform((LAYER_THUMB_RADIUS - 1.0).max(0.0)), |ctx| {
                ctx.declare(inset)
                    .image(tex, [0.0, 0.0, 1.0, 1.0], tint)
                    .finish();
            });
        } else {
            let fill = if disabled { c.surface_strip.with_alpha(0.45) } else { c.text.with_alpha(0.72) };
            ctx.declare(inset)
                .fill(fill)
                .radii(Radii::uniform((LAYER_THUMB_RADIUS - 1.0).max(0.0)))
                .shape(ShapeKind::Squircle)
                .finish();
        }
    }
    if disabled {
        ctx.declare(rect)
            .icon("layer-close-symbolic", c.error.with_alpha(0.85), Some(LAYER_TYPE_BADGE_ICON))
            .finish();
    }
    if editing {
        ctx.declare(rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .stroke(c.accent, 3.0, -2.0, StrokeAlign::Outside)
            .finish();
    } else if state.contains(Interaction::HOVER) || state.contains(Interaction::PRESSED) {
        ctx.declare(rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .stroke(c.text.with_alpha(0.28), 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    }
}

pub fn paint_paper_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    texture_id: Option<u64>,
    editing: bool,
    state: Interaction,
) {
    let c = &theme.palette;
    let radii = Radii::uniform(LAYER_THUMB_RADIUS);
    ctx.declare(rect)
        .fill(mix_opaque(c.panel_opaque, c.text, 0.14))
        .radii(radii)
        .shape(ShapeKind::Squircle)
        .border(Border::new(c.text.with_alpha(0.10), 1.0))
        .finish();
    if let Some(tex) = texture_id {
        let inset = rect.inset(Edges::all(1.0));
        if !inset.is_empty() {
            ctx.with_clip(inset, Radii::uniform((LAYER_THUMB_RADIUS - 1.0).max(0.0)), |ctx| {
                ctx.declare(inset)
                    .image(tex, [0.0, 0.0, 1.0, 1.0], Color::WHITE)
                    .finish();
            });
        }
    } else {
        ctx.declare(rect)
            .icon("layer-paper-symbolic", c.secondary_text, Some(theme.metrics.icon.sm))
            .finish();
    }
    if editing {
        ctx.declare(rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .stroke(c.accent, 3.0, -2.0, StrokeAlign::Outside)
            .finish();
    } else if state.contains(Interaction::HOVER) || state.contains(Interaction::PRESSED) {
        ctx.declare(rect)
            .radii(radii)
            .shape(ShapeKind::Squircle)
            .stroke(c.text.with_alpha(0.28), 1.5, 0.0, StrokeAlign::Inside)
            .finish();
    }
}

pub fn paint_add_paper_row<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    label: &str,
    state: Interaction,
) {
    let c = &theme.palette;
    let m = &theme.metrics;
    let fill = if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.12)
    } else if state.contains(Interaction::HOVER) {
        c.text.with_alpha(0.06)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect).fill(fill).radii(Radii::ZERO).finish();
    }
    let ink = if state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.45)
    } else if state.contains(Interaction::HOVER) || state.contains(Interaction::PRESSED) {
        c.text
    } else {
        c.secondary_text
    };
    let ts = m.typography.label;
    let tw = ctx.measure_text(label, ts, Some((rect.width - m.icon.md - 18.0).max(12.0))).width;
    let gap = 6.0;
    let total = m.icon.md + gap + tw;
    let start_x = (rect.x + (rect.width - total) * 0.5).max(rect.x + LAYER_ROW_PAD_X);
    let ir = Rect::new(start_x, rect.y + (rect.height - m.icon.md) * 0.5, m.icon.md, m.icon.md);
    ctx.declare(ir).icon_id(IconId::intern(icon), ink, Some(m.icon.md)).finish();
    let tr = Rect::new(ir.max_x() + gap, rect.y, (rect.max_x() - ir.max_x() - gap - 4.0).max(0.0), rect.height);
    if !tr.is_empty() {
        ctx.declare(tr)
            .text(label, ts, ink, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }
}

pub fn paint_layer_row_labels<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    row_r: Rect,
    label_r: Rect,
    title: &str,
    subtitle: Option<&str>,
    muted: bool,
) -> Rect {
    let m = &theme.metrics;
    let lh = m.typography.label.line_height;
    let ly = if subtitle.is_some() { row_r.y + m.spacing.xs } else { row_r.y + (row_r.height - lh) * 0.5 };
    let title_r = Rect::new(label_r.x, ly, label_r.width, lh);
    let sub_r = subtitle.map(|_| Rect::new(label_r.x, row_r.y + lm::SUBTITLE_TOP_OFFSET, label_r.width, m.typography.sm.line_height));
    paint_layer_title(ctx, theme, title_r, title, sub_r, subtitle, muted);
    title_r
}

pub fn paint_layer_title<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    title_rect: Rect,
    title: &str,
    subtitle_rect: Option<Rect>,
    subtitle: Option<&str>,
    muted: bool,
) {
    let c = &theme.palette;
    let title_color = if muted { c.secondary_text } else { c.text };
    ctx.declare(title_rect)
        .text(title, theme.metrics.typography.label, title_color, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
    if let (Some(sr), Some(sub)) = (subtitle_rect, subtitle) {
        ctx.declare(sr)
            .text(sub, theme.metrics.typography.caption, c.secondary_text, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .text_tabular_nums(true)
            .finish();
    }
}

pub fn paint_layer_icon<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    size: f32,
    tone: LayerIconTone,
    state: Interaction,
) {
    let c = &theme.palette;
    if !state.contains(Interaction::DISABLED) {
        let bg = if state.contains(Interaction::PRESSED) {
            c.text.with_alpha(0.16)
        } else if state.contains(Interaction::HOVER) {
            c.text.with_alpha(0.08)
        } else {
            Color::TRANSPARENT
        };
        if bg.0[3] > 0.001 {
            ctx.declare(rect)
                .fill(bg)
                .radii(Radii::uniform(theme.metrics.radius.sm))
                .shape(ShapeKind::Squircle)
                .finish();
        }
    }
    let color = if state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.42)
    } else {
        match tone {
            LayerIconTone::Active => c.text,
            LayerIconTone::Dim => c.secondary_text.with_alpha(0.45),
            LayerIconTone::Accent => c.accent,
            LayerIconTone::Subtle => c.secondary_text,
        }
    };
    ctx.declare(rect).icon_id(IconId::intern(icon), color, Some(size)).finish();
}

pub fn paint_layer_header_toggle<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    icon_size: f32,
    state: Interaction,
) {
    let c = &theme.palette;
    let disabled = state.contains(Interaction::DISABLED);
    let selected = state.contains(Interaction::SELECTED);
    let fill = if disabled {
        Color::TRANSPARENT
    } else if selected {
        c.selection
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.16)
    } else if state.contains(Interaction::HOVER) {
        c.control_hover
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radii(Radii::uniform(theme.metrics.radius.control))
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let ink = if disabled {
        c.secondary_text.with_alpha(0.42)
    } else if selected {
        c.accent
    } else {
        c.text
    };
    ctx.declare(rect).icon_id(IconId::intern(icon), ink, Some(icon_size)).finish();
}

pub fn paint_layer_footer_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon_rect: Rect,
    icon: &str,
    state: Interaction,
) {
    let c = &theme.palette;
    let disabled = state.contains(Interaction::DISABLED);
    let fill = if disabled {
        Color::TRANSPARENT
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(0.16)
    } else if state.contains(Interaction::HOVER) {
        c.control_hover
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(fill)
            .radii(Radii::uniform(theme.metrics.radius.control))
            .shape(ShapeKind::Squircle)
            .finish();
    }
    let ink = if disabled { c.secondary_text.with_alpha(0.42) } else { c.text };
    ctx.declare(icon_rect)
        .icon_id(IconId::intern(icon), ink, Some(theme.metrics.icon.md))
        .finish();
}

pub fn paint_layer_connection<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    kind: LayerConnectionKind,
    thumb_x: f32,
    y_top: f32,
    y_bottom: f32,
) {
    let c = &theme.palette;
    if y_bottom <= y_top {
        return;
    }
    match kind {
        LayerConnectionKind::Clip => {
            let line = Rect::new(thumb_x - 3.5, y_top, 2.0, y_bottom - y_top);
            ctx.declare(line)
                .fill(c.relationship)
                .radii(Radii::uniform(1.0))
                .finish();
        }
        LayerConnectionKind::Effect => {
            let x = thumb_x + 15.0;
            let color = c.text.with_alpha(0.55);
            let mid = (y_top + y_bottom) * 0.5;
            let half_glyph = LAYER_TYPE_BADGE_ICON * 0.5 + 1.0;
            let upper_h = (mid - half_glyph - y_top).max(0.0);
            if upper_h >= 1.0 {
                ctx.declare(Rect::new(x - 0.5, y_top, 1.0, upper_h))
                    .fill(color)
                    .finish();
            }
            let lower_y = mid + half_glyph;
            let lower_h = (y_bottom - lower_y).max(0.0);
            if lower_h >= 1.0 {
                ctx.declare(Rect::new(x - 0.5, lower_y, 1.0, lower_h))
                    .fill(color)
                    .finish();
            }
            let glyph_r = Rect::new(
                x - LAYER_TYPE_BADGE_ICON * 0.5,
                mid - LAYER_TYPE_BADGE_ICON * 0.5,
                LAYER_TYPE_BADGE_ICON,
                LAYER_TYPE_BADGE_ICON,
            );
            ctx.declare(glyph_r)
                .icon("layer-effect-link-symbolic", color, Some(LAYER_TYPE_BADGE_ICON))
                .finish();
        }
    }
}

pub fn paint_layer_drop_hint<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    row_rect: Rect,
    thumb_rect: Rect,
    kind: LayerDropKind,
) {
    let accent = theme.palette.accent;
    match kind {
        LayerDropKind::Above => {
            ctx.declare(Rect::new(row_rect.x, row_rect.y, row_rect.width, 2.0))
                .fill(accent)
                .radii(Radii::uniform(1.0))
                .finish();
        }
        LayerDropKind::Below => {
            ctx.declare(Rect::new(row_rect.x, row_rect.max_y() - 2.0, row_rect.width, 2.0))
                .fill(accent)
                .radii(Radii::uniform(1.0))
                .finish();
        }
        LayerDropKind::Into => {
            ctx.declare(row_rect)
                .fill(accent.with_alpha(0.08))
                .radii(Radii::ZERO)
                .finish();
            ctx.declare(row_rect)
                .radii(Radii::ZERO)
                .stroke(accent, 2.0, 0.0, StrokeAlign::Inside)
                .finish();
        }
        LayerDropKind::Attach => {
            let radii = Radii::uniform(LAYER_THUMB_RADIUS);
            ctx.declare(thumb_rect)
                .fill(accent.with_alpha(0.12))
                .radii(radii)
                .shape(ShapeKind::Squircle)
                .finish();
            ctx.declare(thumb_rect)
                .radii(radii)
                .shape(ShapeKind::Squircle)
                .stroke(accent, 2.0, 0.0, StrokeAlign::Inside)
                .finish();
        }
    }
}

pub fn paint_layer_drag_ghost<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    label: &str,
) {
    let c = &theme.palette;
    let radii = Radii::uniform(theme.metrics.radius.sm);
    ctx.declare(rect)
        .fill(c.surface.with_alpha(0.7))
        .radii(radii)
        .shape(ShapeKind::Squircle)
        .border(Border::new(c.accent.with_alpha(0.7), 1.5))
        .finish();
    ctx.declare(rect.inset(Edges::all(6.0)))
        .text(label, theme.metrics.typography.label, c.text.with_alpha(0.7), TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

pub fn paint_layer_swipe_action<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon: &str,
    label: &str,
    tone: LayerSwipeTone,
    state: Interaction,
) {
    let c = &theme.palette;
    let disabled = state.contains(Interaction::DISABLED);
    let base_fill = match tone {
        LayerSwipeTone::Lock => mix_opaque(c.panel_opaque, c.text, 0.16),
        LayerSwipeTone::Duplicate => mix_opaque(c.panel_opaque, c.text, 0.24),
        LayerSwipeTone::Delete => c.swipe_destructive_fill,
    };
    let fill = if disabled {
        base_fill.with_alpha(0.45)
    } else if state.contains(Interaction::PRESSED) {
        mix_opaque(base_fill, c.text, 0.14)
    } else if state.contains(Interaction::HOVER) {
        mix_opaque(base_fill, c.text, 0.08)
    } else {
        base_fill
    };
    let ink = match tone {
        LayerSwipeTone::Delete => c.accent_fg,
        LayerSwipeTone::Lock | LayerSwipeTone::Duplicate => c.text,
    };
    let ink = if disabled { ink.with_alpha(0.45) } else { ink };
    ctx.declare(rect).fill(fill).radii(Radii::ZERO).finish();
    let icon_sz = theme.metrics.icon.sm;
    if rect.width >= 36.0 {
        let ir = Rect::new(rect.x + (rect.width - icon_sz) * 0.5, rect.y + 4.0, icon_sz, icon_sz);
        ctx.declare(ir).icon_id(IconId::intern(icon), ink, Some(icon_sz)).finish();
        let lr = Rect::new(
            rect.x + 2.0,
            ir.max_y() + 1.0,
            (rect.width - 4.0).max(0.0),
            (rect.max_y() - ir.max_y() - 2.0).max(0.0),
        );
        if !lr.is_empty() {
            ctx.declare(lr)
                .text(label, theme.metrics.typography.caption, ink, TextAlign::Center)
                .text_truncate(TextTruncate::Ellipsis)
                .finish();
        }
    } else {
        ctx.declare(rect).icon_id(IconId::intern(icon), ink, Some(icon_sz)).finish();
    }
}

pub fn paint_layer_inline_rename<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    geometry: &InlineEditorGeometry,
    state: Interaction,
) {
    TextInputView {
        class: CapyClass,
        rect,
        geometry,
        state: state | Interaction::FOCUSED,
    }
    .paint(ctx, theme);
}

#[cfg(test)]
mod tests {
    use ctk::{Component, Components, Interaction, PaintCtx, SceneAssembly};
    use ctk_scene::{DrawCmd, Radii, Rect, StrokeAlign, TransformTree};

    use super::*;

    struct TestComp<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme)> Component for TestComp<F> {
        type Key = u8;
        type BuildCtx<'a> = CapyTheme;
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn fingerprint(&self, _: &CapyTheme) -> u64 { 1 }
        fn build(&mut self, theme: &CapyTheme, ctx: &mut PaintCtx<'_, (), u8>) {
            if let Some(f) = self.0.take() { f(ctx, theme); }
        }
    }

    fn paint_with<F: FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme)>(f: F) -> Vec<DrawCmd> {
        let theme = CapyTheme::dark_default();
        let mut comps = Components::new();
        comps.push(TestComp(Some(f)));
        let mut asm = SceneAssembly::new(TransformTree::new(), [400.0, 400.0], 1.0, 0.0);
        let mut splice = asm.splice_target();
        comps.build_scene(&theme, [400.0, 400.0], 1.0, &mut splice);
        asm.list.commands
    }

    #[test]
    fn flat_row_emits_zero_quads_at_rest_and_borderless_selection_when_selected() {
        let idle = paint_with(|ctx, t| {
            paint_layer_row_frame(ctx, t, Rect::new(0.0, 0.0, 220.0, 36.0), false, Interaction::default());
        });
        assert!(idle.is_empty());

        let selected = paint_with(|ctx, t| {
            paint_layer_row_frame(ctx, t, Rect::new(0.0, 0.0, 220.0, 36.0), false, Interaction::SELECTED);
        });
        assert_eq!(selected.len(), 1);
        match &selected[0] {
            DrawCmd::QuadSdf { radii, border_width, fill, .. } => {
                assert_eq!(*radii, Radii::ZERO);
                assert_eq!(*border_width, 0.0);
                assert_eq!(*fill, CapyTheme::dark_default().palette.selection.0);
            }
            other => panic!("expected QuadSdf, got {other:?}"),
        }
    }

    #[test]
    fn thumbnail_editing_outline_is_3px_accent_inset_neg2_and_independent_of_row_selection() {
        let cmds = paint_with(|ctx, t| {
            paint_layer_thumbnail(ctx, t, &LayerThumbSpec {
                rect: Rect::new(10.0, 4.0, LAYER_THUMB_SIZE, LAYER_THUMB_SIZE),
                texture_id: None,
                fill_color: None,
                fallback_icon: None,
                editing: true,
                type_badge_icon: Some("layer-folder-symbolic"),
                pass_through_icon: None,
                state: Interaction::default(),
            });
        });
        let stroke = cmds.iter().find_map(|c| match c {
            DrawCmd::StrokeQuad { width, offset, align, color, .. } => Some((*width, *offset, *align, *color)),
            _ => None,
        }).expect("editing accent stroke");
        assert_eq!(stroke.0, 3.0);
        assert_eq!(stroke.1, -2.0);
        assert_eq!(stroke.2, StrokeAlign::Outside);
        assert_eq!(stroke.3, CapyTheme::dark_default().palette.accent.0);
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-folder-symbolic")));
    }

    #[test]
    fn connections_and_all_four_drop_hints_render_distinct_geometry() {
        let clip_cmds = paint_with(|ctx, t| {
            paint_layer_connection(ctx, t, LayerConnectionKind::Clip, 48.0, 10.0, 90.0);
        });
        assert!(clip_cmds.iter().any(|c| matches!(
            c,
            DrawCmd::QuadSdf { rect, fill, .. }
                if (rect.width - 2.0).abs() < 0.01 && *fill == CapyTheme::dark_default().palette.relationship.0
        )));

        let fx_cmds = paint_with(|ctx, t| {
            paint_layer_connection(ctx, t, LayerConnectionKind::Effect, 48.0, 10.0, 90.0);
        });
        assert!(fx_cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-effect-link-symbolic")));

        let row = Rect::new(0.0, 0.0, 220.0, 36.0);
        let thumb = Rect::new(40.0, 4.0, 28.0, 28.0);
        for kind in [LayerDropKind::Above, LayerDropKind::Below, LayerDropKind::Into, LayerDropKind::Attach] {
            let cmds = paint_with(|ctx, t| paint_layer_drop_hint(ctx, t, row, thumb, kind));
            assert!(!cmds.is_empty());
        }
    }

    #[test]
    fn swipe_delete_uses_destructive_fill_and_white_ink() {
        let theme = CapyTheme::dark_default();
        let cmds = paint_with(|ctx, t| {
            paint_layer_swipe_action(
                ctx, t, Rect::new(0.0, 0.0, 72.0, 36.0),
                "layer-delete-symbolic", "Delete", LayerSwipeTone::Delete, Interaction::default(),
            );
        });
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == theme.palette.swipe_destructive_fill.0)));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { tint, .. } if *tint == theme.palette.accent_fg.0)));
    }

    #[test]
    fn depth_indent_single_indent_slots_swipe_return_and_footer_icons() {
        assert_eq!(layer_depth_indent(0), 0.0);
        assert_eq!(layer_depth_indent(1), 8.0);
        assert_eq!(layer_depth_indent(3), 24.0);
        assert_eq!(layer_depth_indent(6), 24.0);
        let m = &crate::CAPY_METRICS;
        let row = Rect::new(0.0, 0.0, 240.0, 36.0);
        let s0 = LayerRowSlots::compute(row, 0, false, false, false, false, m);
        let s1 = LayerRowSlots::compute(row, 1, false, false, false, false, m);
        assert!((s1.thumb.x - s0.thumb.x - 8.0).abs() < 0.01);
        assert!((s1.thumb.x - layer_row_thumb_x(0.0, 1, m)).abs() < 0.01);

        let ret = SwipeReturn { from: -144.0, to: 0.0, start_ns: 1_000_000 };
        assert!((ret.eval(1_000_000).0 + 144.0).abs() < 0.01);
        let mid = ret.eval(1_000_000 + LAYER_SWIPE_RETURN_NS / 2).0;
        assert!(mid > -144.0 && mid < 0.0);
        assert_eq!(ret.eval(1_000_000 + LAYER_SWIPE_RETURN_NS), (0.0, true));

        assert_eq!(layer_footer_button_icon(LayerFooterButton::NewLayer), "layer-add-layer-symbolic");
        assert_eq!(layer_footer_button_icon(LayerFooterButton::NewGroup), "layer-folder-symbolic");
        assert_eq!(layer_footer_button_icon(LayerFooterButton::ImportImage), "layer-image-symbolic");
        assert_eq!(layer_footer_button_icon(LayerFooterButton::Delete), "layer-delete-symbolic");
        assert_eq!(layer_footer_button_icon(LayerFooterButton::AddFilter), "layer-add-filter-symbolic");
        assert_eq!(resolve_layer_drop_kind(true, false, 0.5, false), LayerDropKind::Into);
        assert_eq!(resolve_layer_drop_kind(false, false, 0.5, true), LayerDropKind::Attach);
    }
}
