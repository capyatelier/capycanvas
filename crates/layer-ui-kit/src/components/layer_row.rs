use accesskit::{Action, NodeId, Role};
use ctk::a11y::{FocusPriority, labeled_button, labeled_node};
use ctk::{Border, Flex, InlineEditorGeometry, Interaction, Main, PaintCtx, Span, TextInputView, place};
use ctk_scene::{Color, Edges, FillStyle, IconId, Radii, Rect, ShapeKind, StrokeAlign, TextAlign, TextTruncate};
use layer_ui::{LayerConnection, LayerFooterButton, LayerRelationKind, LayerState, Localizer, MessageId, NativeCaption};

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
    pub fn for_layer(row: Rect, layer: &LayerState, m: &CapyMetrics) -> Self {
        Self::for_mode(row, layer, m, false)
    }
    fn for_mode(row: Rect, layer: &LayerState, m: &CapyMetrics, compact: bool) -> Self {
        let (sp, ic) = (m.spacing, m.icon);
        let sq = |size| Span::Center { size };
        let btn = (Main::Fixed(lm::ACTION_BTN_SIZE), sq(lm::ACTION_BTN_SIZE));
        let mut slots = Flex::row().slot_after(sp.xs, btn.0, btn.1);
        if !compact { slots = slots.slot_after(sp.xs, btn.0, btn.1); }
        slots = slots.slot_after(sp.xs + layer_depth_indent(layer.depth), Main::Fixed(LAYER_THUMB_SIZE), sq(LAYER_THUMB_SIZE));
        let selection_layer = layer.selection_layer && !compact;
        let mut trail = sp.sm;
        if selection_layer {
            slots = slots.slot_after(trail, btn.0, btn.1);
            trail = sp.xs;
        }
        if layer.has_mask {
            slots = slots
                .slot_after(trail, Main::Fixed(ic.sm), sq(ic.xl))
                .slot_after(sp.xs, Main::Fixed(LAYER_THUMB_SIZE), sq(LAYER_THUMB_SIZE));
            trail = sp.sm;
        }
        if layer.paper.is_some() {
            slots = slots.slot_after(trail, Main::Fixed(LAYER_THUMB_SIZE), sq(LAYER_THUMB_SIZE));
            trail = sp.sm;
        }
        slots = slots
            .slot_after(trail + sp.xs, Main::Fill { min: lm::LABEL_MIN_WIDTH }, Span::FILL)
            .slot_after(sp.sm, Main::Fixed(ic.chevron), sq(ic.chevron));
        if layer.can_drop_below {
            slots = slots.slot_after(sp.sm, Main::Fixed(ic.md), sq(ic.md));
        }
        let inner = place(row, Span::inset(sp.pad_compact, 0.0), Span::FILL);
        let mut rects = slots.place(inner).map(|(_, r)| r);
        let mut next = || rects.next().unwrap_or(Rect::ZERO);
        Self {
            eye: next(),
            sel: if compact { Rect::ZERO } else { next() },
            thumb: next(),
            load: selection_layer.then(&mut next),
            mask: layer.has_mask.then(|| (next(), next())),
            paper: layer.paper.is_some().then(&mut next),
            label: next(),
            lock: next(),
            grip: layer.can_drop_below.then(&mut next),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerRowHitGeometry {
    pub row: Rect,
    pub thumb: Rect,
    pub grip: Option<Rect>,
}

impl LayerRowHitGeometry {
    pub fn relative_to_body(row: Rect, slots: LayerRowSlots, body: Rect) -> Self {
        Self { row, thumb: slots.thumb, grip: slots.grip }.translated(-body.x, -body.y)
    }

    pub fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            row: self.row.translate(dx, dy), thumb: self.thumb.translate(dx, dy),
            grip: self.grip.map(|r| r.translate(dx, dy)),
        }
    }

    pub fn at_body(self, body: Rect) -> Self { self.translated(body.x, body.y) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerRowControl { Visibility, Selection, Load, Link, Mask, Paper }

#[derive(Default)]
pub struct LayerRowInteraction {
    pub row: Interaction,
    pub rename: Interaction,
    controls: [Interaction; 6],
}

impl LayerRowInteraction {
    pub fn set(&mut self, control: LayerRowControl, state: Interaction) { self.controls[control as usize] = state; }
    fn get(&self, control: LayerRowControl) -> Interaction { self.controls[control as usize] }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerA11yKind { Row, Visibility, Selection, Name, RenameInput }

pub struct LayerRowA11yIds {
    pub list: NodeId, pub row: NodeId, pub visibility: NodeId, pub selection: NodeId,
    pub name: NodeId, pub rename: NodeId, pub rename_run: NodeId,
}

pub struct LayerRowMountedBounds {
    pub body: Rect,
    pub visibility: Option<Rect>,
    pub selection: Option<Rect>,
    pub rename: Option<Rect>,
    pub clip: Rect,
}

pub struct LayerRowView<'a> {
    pub row: Rect,
    pub slots: LayerRowSlots,
    pub body: Rect,
    pub rename_box: Option<Rect>,
    pub layer: &'a LayerState,
    rename: Option<&'a InlineEditorGeometry>,
    subtitle: Option<String>,
}

impl<'a> LayerRowView<'a> {
    pub fn new(row: Rect, layer: &'a LayerState, m: &CapyMetrics, rename: Option<&'a InlineEditorGeometry>, opacity_override: Option<f32>) -> Self {
        Self::with_mode(row, layer, m, rename, opacity_override, false)
    }
    pub fn with_mode(row: Rect, layer: &'a LayerState, m: &CapyMetrics, rename: Option<&'a InlineEditorGeometry>, opacity_override: Option<f32>, compact: bool) -> Self {
        let slots = LayerRowSlots::for_mode(row, layer, m, compact);
        let body = Rect::new(slots.thumb.x, row.y, (row.max_x() - slots.thumb.x).max(lm::BODY_HIT_MIN_WIDTH), row.height);
        let rename_box = rename.map(|_| layer_rename_box_rect(row, slots.label, m));
        Self { row, slots, body, layer, rename, rename_box,
            subtitle: (!compact).then(|| layer_row_subtitle(rename.is_some(), opacity_override, &layer.description)).flatten() }
    }

    pub fn wants_thumbnail(&self) -> bool { self.layer.has_thumbnail && !self.layer.adjustment_effect }
    pub fn hit_geometry(&self) -> LayerRowHitGeometry { LayerRowHitGeometry::relative_to_body(self.row, self.slots, self.body) }
    pub fn controls(&self) -> impl Iterator<Item = (LayerRowControl, Rect)> {
        use LayerRowControl as C;
        let s = self.slots;
        [Some((C::Visibility, s.eye)), Some((C::Selection, s.sel)), s.load.map(|r| (C::Load, r)),
         s.mask.map(|(r, _)| (C::Link, r)), s.mask.map(|(_, r)| (C::Mask, r)), s.paper.map(|r| (C::Paper, r))]
            .into_iter().flatten().filter(|(_, rect)| !rect.is_empty())
    }

    pub fn declare_accessibility<T, O: Clone>(
        &self, ctx: &mut PaintCtx<'_, T, O>, loc: &Localizer, ids: LayerRowA11yIds,
        bounds: LayerRowMountedBounds, owner: O, mut bind: impl FnMut(NodeId, LayerA11yKind),
    ) {
        if !ctx.declares_a11y() { return; }
        let layer = self.layer;
        let visible = |r: Rect| r.intersect(bounds.clip);
        let raw_row = self.hit_geometry().at_body(bounds.body).row;
        let row = visible(raw_row);
        let sy = ctx.scroll_y();
        let raw = |r: Rect| r.translate(0., sy);
        if row.is_empty() { return; }
        bind(ids.row, LayerA11yKind::Row);
        ctx.a11y_owned_scrolled(Some(ids.list), ids.row, owner.clone(), raw(raw_row), bounds.clip, || {
            let mut n = labeled_node(Role::ListItem, format!("layer-row-{}", layer.id), NativeCaption::LayerRow { title: layer.label.clone() }.message(loc), Some(row));
            for action in [Action::Click, Action::ScrollIntoView, Action::Focus, Action::ShowContextMenu] { n.add_action(action); }
            n
        });
        for (kind, node, rect, tag, message) in [
            (LayerA11yKind::Visibility, ids.visibility, bounds.visibility, "visibility", MessageId::RESOURCES_LAYER_MENU_VISIBILITY),
            (LayerA11yKind::Selection, ids.selection, bounds.selection, "selection", MessageId::NATIVE_SEARCH_SELECTED),
        ] {
            if let Some(rect) = rect {
                let r = visible(rect);
                if r.is_empty() { continue; }
                bind(node, kind);
                ctx.a11y_owned_scrolled(Some(ids.row), node, owner.clone(), raw(rect), bounds.clip, || {
                    let label = loc.text(message);
                    let mut n = labeled_button(format!("layer-{}-{tag}", layer.id), label.as_ref(), r);
                    if kind == LayerA11yKind::Selection && layer.selected { n.set_state_description(label.as_ref()); }
                    n
                });
            }
        }
        if let (Some(geometry), Some(rect)) = (self.rename, bounds.rename.filter(|r| !visible(*r).is_empty())) {
            let r = visible(rect);
            bind(ids.rename, LayerA11yKind::RenameInput);
            let (input, text) = geometry.accessibility(format!("layer-{}-rename", layer.id), "Rename layer", r, ids.rename_run);
            ctx.a11y_owned_scrolled(None, ids.rename_run, owner.clone(), raw(rect), bounds.clip, || text);
            ctx.a11y_owned_scrolled(Some(ids.row), ids.rename, owner.clone(), raw(rect), bounds.clip, || input);
            ctx.request_focus(FocusPriority::INLINE_EDIT, ids.rename);
        }
        let name = visible(bounds.body);
        if !name.is_empty() {
            bind(ids.name, LayerA11yKind::Name);
            ctx.a11y_owned_scrolled(Some(ids.row), ids.name, owner, raw(bounds.body), bounds.clip, || labeled_button(format!("layer-{}-name", layer.id), layer.label.as_str(), name));
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint<T, O>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, interaction: &LayerRowInteraction,
        thumbnail: Option<u64>, mask_thumbnail: Option<u64>, dragging: bool,
        mut element: impl FnMut(super::ElementKind, Rect, Option<&str>),
    ) {
        use {LayerIconTone as Tone, LayerRowControl as C, super::ElementKind as E};
        let (layer, row, slots, ic) = (self.layer, self.row, self.slots, theme.metrics.icon);
        let state = interaction.row.with(Interaction::SELECTED, layer.selected);
        element(E::ListRow, row, Some(&layer.label));
        paint_layer_row_frame(ctx, theme, row, dragging, state);
        let visible = layer.visible && !layer.visibility_blocked;
        paint_layer_icon(ctx, theme, slots.eye, if visible { "layer-eye-symbolic" } else { "layer-eye-hidden-symbolic" },
            ic.md, if visible { Tone::Active } else { Tone::Dim }, interaction.get(C::Visibility));
        element(E::Button, slots.eye, Some("visibility"));
        if !slots.sel.is_empty() {
            paint_layer_icon(ctx, theme, slots.sel, layer.selection_icon, ic.md,
                if layer.drawing || layer.selected { Tone::Accent } else { Tone::Subtle }, interaction.get(C::Selection));
            element(E::Button, slots.sel, Some(layer.selection_icon));
        }

        let wants_thumb = self.wants_thumbnail();
        element(E::Button, slots.thumb, None);
        if wants_thumb { element(E::CustomDrawing, slots.thumb, None); }
        let folder_icon = layer.group.then_some(if layer.collapsed { "layer-folder-symbolic" } else { "layer-folder-open-symbolic" });
        paint_layer_thumbnail(ctx, theme, &LayerThumbSpec {
            rect: slots.thumb, texture_id: thumbnail,
            fill_color: layer.fill_color.as_ref().map(|fc| crate::theme::srgb_from_rgb_color(fc.color)),
            fallback_icon: (!wants_thumb).then(|| folder_icon.or(layer.content_icon.as_deref())).flatten(),
            editing: layer.content_selected,
            type_badge_icon: wants_thumb.then(|| folder_icon.or_else(|| (!layer.selection_layer).then_some(layer.content_icon.as_deref()).flatten())).flatten(),
            pass_through_icon: layer.pass_through.then_some("layer-group-pass-through-symbolic"),
            state,
        });
        if let Some(r) = slots.load {
            let icon = "layer-selection-load-symbolic";
            paint_layer_icon(ctx, theme, r, icon, ic.md, Tone::Active, interaction.get(C::Load));
            element(E::Button, r, Some(icon));
        }
        if let Some((link, mask)) = slots.mask {
            let icon = if layer.mask_linked { "layer-link-symbolic" } else { "layer-unlink-symbolic" };
            paint_layer_icon(ctx, theme, link, icon, ic.xs, Tone::Subtle, interaction.get(C::Link));
            element(E::Button, link, Some(icon));
            element(E::Button, mask, None); element(E::CustomDrawing, mask, None);
            paint_layer_mask_thumbnail(ctx, theme, mask, mask_thumbnail, layer.mask_selected, !layer.mask_enabled, interaction.get(C::Mask));
        }
        if let Some(r) = slots.paper {
            element(E::Button, r, Some("paper-texture"));
            paint_paper_tile(ctx, theme, r, None, layer.content_selected && !wants_thumb, interaction.get(C::Paper));
        }
        if let Some(r) = slots.grip {
            ctx.declare(r).icon("layer-grip-symbolic", theme.palette.secondary_text.with_alpha(0.45), Some(ic.md)).finish();
        }
        if layer.locked || layer.alpha_locked {
            ctx.declare(slots.lock).icon(if layer.locked { "layer-lock-symbolic" } else { "layer-alpha-lock-symbolic" },
                theme.palette.secondary_text, Some(ic.chevron)).finish();
        }
        if let (Some(geometry), Some(r)) = (self.rename, self.rename_box) {
            paint_layer_inline_rename(ctx, theme, r, geometry, interaction.rename);
            element(E::TextRun, r, Some(&geometry.display_text));
        } else {
            let title = paint_layer_row_labels(ctx, theme, row, slots.label, &layer.label, self.subtitle.as_deref(), !visible);
            element(E::TextRun, title, Some(&layer.label));
        }
    }
}

pub fn paint_layer_connections<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, list: Rect,
    layers: &[LayerState], connections: &[LayerConnection], visible: std::ops::Range<usize>,
) {
    paint_layer_connections_mode(ctx, theme, list, layers, connections, visible, false);
}

pub fn paint_layer_connections_mode<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, list: Rect,
    layers: &[LayerState], connections: &[LayerConnection], visible: std::ops::Range<usize>, compact: bool,
) {
    if connections.is_empty() || visible.is_empty() { return; }
    let m = &theme.metrics;
    let order: std::collections::HashMap<_, _> = layers.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
    let anchor = &layers[visible.start];
    let row = Rect::new(list.x, list.y + visible.start as f32 * m.layer_row_stride(), list.width, m.layer_row_height);
    let column = LayerRowSlots::for_mode(row, anchor, m, compact).thumb.x - layer_depth_indent(anchor.depth);
    for conn in connections {
        let (Some(&a), Some(&b)) = (order.get(&conn.from), order.get(&conn.to)) else { continue; };
        if a >= b || a >= visible.end || b < visible.start { continue; }
        let kind = match conn.kind {
            LayerRelationKind::Clip => LayerConnectionKind::Clip,
            LayerRelationKind::Effect if b == a + 1 => LayerConnectionKind::Effect,
            LayerRelationKind::Effect => continue,
        };
        let (top, bottom) = layer_connection_span(kind, list.y, m.layer_row_stride(), m.layer_row_height, a, b);
        paint_layer_connection(ctx, theme, kind, column + layer_depth_indent(conn.depth), top, bottom);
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

fn tile_background<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, solid: Option<Color>) {
    let c = &theme.palette;
    let element = ctx.declare(rect).radii(Radii::uniform(LAYER_THUMB_RADIUS)).shape(ShapeKind::Squircle)
        .border(Border::new(c.text.with_alpha(0.10), 1.0));
    match solid {
        Some(color) => element.fill(color),
        None => element.fill_style(FillStyle::checker(4.0, c.checker_light.0, c.checker_dark.0)),
    }.finish();
}

fn tile_content<T, O>(ctx: &mut PaintCtx<'_, T, O>, rect: Rect, texture_id: Option<u64>, tint: Color, fill: Option<Color>) {
    let inset = rect.inset(Edges::all(1.0));
    if inset.is_empty() { return; }
    let radii = Radii::uniform((LAYER_THUMB_RADIUS - 1.0).max(0.0));
    if let Some(tex) = texture_id {
        ctx.with_clip(inset, radii, |ctx| {
            ctx.declare(inset).image(tex, [0.0, 0.0, 1.0, 1.0], tint).finish();
        });
    } else if let Some(color) = fill {
        ctx.declare(inset).fill(color).radii(radii).shape(ShapeKind::Squircle).finish();
    }
}

fn tile_outline<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, editing: bool, state: Interaction, content: bool) {
    let c = &theme.palette;
    let (ink, width, offset, align) = if editing { (c.accent, 3.0, -2.0, StrokeAlign::Outside) }
        else if state.is_pressed() { (c.text.with_alpha(if content { 0.35 } else { 0.28 }), 1.5, 0.0, StrokeAlign::Inside) }
        else if state.is_hovered() { (c.text.with_alpha(if content { 0.22 } else { 0.28 }), 1.5, 0.0, StrokeAlign::Inside) }
        else { return; };
    ctx.declare(rect).radii(Radii::uniform(LAYER_THUMB_RADIUS)).shape(ShapeKind::Squircle)
        .stroke(ink, width, offset, align).finish();
}

pub fn paint_layer_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: &LayerThumbSpec<'_>,
) {
    let c = &theme.palette;
    if let Some(icon) = spec.fallback_icon && spec.texture_id.is_none() && spec.fill_color.is_none() {
        ctx.declare(spec.rect).icon_id(IconId::intern(icon), c.text, Some(theme.metrics.icon.xl)).finish();
    } else {
        tile_background(ctx, theme, spec.rect, None);
        tile_content(ctx, spec.rect, spec.texture_id, Color::WHITE, spec.fill_color.map(|rgba| rgba_from_slice(c.text, rgba)));
    }
    tile_outline(ctx, theme, spec.rect, spec.editing, spec.state, true);
    for (icon, x, ink) in [
        (spec.type_badge_icon, spec.rect.max_x() - LAYER_TYPE_BADGE_SIZE, c.text),
        (spec.pass_through_icon, spec.rect.x, c.accent),
    ] {
        let Some(icon) = icon else { continue };
        let badge = Rect::new(x, spec.rect.max_y() - LAYER_TYPE_BADGE_SIZE, LAYER_TYPE_BADGE_SIZE, LAYER_TYPE_BADGE_SIZE);
        ctx.declare(badge).fill(c.text_input_fill).radii(Radii::uniform(2.0)).finish();
        ctx.declare(badge.inset(Edges::all(1.0))).icon_id(IconId::intern(icon), ink, Some(LAYER_TYPE_BADGE_ICON)).finish();
    }
}

pub fn paint_layer_mask_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, texture_id: Option<u64>,
    editing: bool, disabled: bool, state: Interaction,
) {
    let c = &theme.palette;
    tile_background(ctx, theme, rect, None);
    let tint = if disabled { Color::WHITE.with_alpha(0.45) } else { Color::WHITE };
    let fill = if disabled { c.surface_strip.with_alpha(0.45) } else { c.text.with_alpha(0.72) };
    tile_content(ctx, rect, texture_id, tint, Some(fill));
    if disabled {
        ctx.declare(rect).icon("layer-close-symbolic", c.error.with_alpha(0.85), Some(LAYER_TYPE_BADGE_ICON)).finish();
    }
    tile_outline(ctx, theme, rect, editing, state, false);
}

pub fn paint_paper_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, texture_id: Option<u64>,
    editing: bool, state: Interaction,
) {
    let c = &theme.palette;
    tile_background(ctx, theme, rect, Some(mix_opaque(c.panel_opaque, c.text, 0.14)));
    if texture_id.is_some() {
        tile_content(ctx, rect, texture_id, Color::WHITE, None);
    } else {
        ctx.declare(rect).icon("layer-paper-symbolic", c.secondary_text, Some(theme.metrics.icon.sm)).finish();
    }
    tile_outline(ctx, theme, rect, editing, state, false);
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
    let tr = Rect::new(
        ir.max_x() + gap,
        rect.y + (rect.height - ts.line_height) * 0.5,
        (rect.max_x() - ir.max_x() - gap - 4.0).max(0.0),
        ts.line_height,
    );
    if !tr.is_empty() {
        ctx.declare(tr)
            .text(label, ts, ink, TextAlign::Start)
            .text_truncate(TextTruncate::Ellipsis)
            .max_lines(Some(1))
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

pub struct BubbleCardLayout {
    pub content: Rect,
    pub divider: Rect,
    pub add: Option<(Rect, Rect)>,
    pub disclosure: Rect,
    pub chevron: Rect,
    pub icon: Option<Rect>,
    pub label: Rect,
    pub summary: Option<Rect>,
    pub align: TextAlign,
}
impl BubbleCardLayout {
    pub fn compute(body: Rect, full: bool, properties: bool, has_summary: bool, m: &CapyMetrics) -> Self {
        let content = Rect::new(body.x, body.y, body.width, (body.height - layer_ui::LayerDrawerSizing::FOOTER_HEIGHT).max(0.));
        let footer = Rect::new(body.x, content.max_y(), body.width, body.height - content.height);
        let divider = Rect::new(footer.x, footer.y, footer.width, 1.0);
        let mut disclosure = Rect::new(footer.x, footer.y + 1.0, footer.width, (footer.height - 1.0).max(0.));
        let add = (!full && !properties).then(|| {
            let rect = Rect::new(disclosure.x, disclosure.y, disclosure.height, disclosure.height);
            disclosure.x += rect.width;
            disclosure.width -= rect.width;
            (rect, place(rect, Span::Center { size: m.icon.md }, Span::Center { size: m.icon.md }))
        });
        let chevron = Rect::new(disclosure.max_x() - m.spacing.panel_inset - m.icon.sm, disclosure.y + (disclosure.height - m.icon.sm) * 0.5, m.icon.sm, m.icon.sm);
        let mut x = disclosure.x + m.spacing.panel_inset;
        let icon = full.then(|| {
            let rect = Rect::new(x, disclosure.y + (disclosure.height - m.icon.md) * 0.5, m.icon.md, m.icon.md);
            x += rect.width + m.spacing.sm;
            rect
        });
        let width = (chevron.x - m.spacing.sm - x).max(0.0);
        let label_height = m.typography.body.line_height;
        let summary_height = if has_summary { m.typography.caption.line_height } else { 0.0 };
        let y = disclosure.y + (disclosure.height - label_height - summary_height) * 0.5;
        Self { content, divider, add, disclosure, chevron, icon, label: Rect::new(x, y, width, label_height),
            summary: has_summary.then(|| Rect::new(x, y + label_height, width, summary_height)),
            align: if full { TextAlign::Start } else { TextAlign::End } }
    }
}

pub fn paint_layer_footer_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon_rect: Rect,
    icon: &str,
    state: Interaction,
) {
    let ink = super::charts::paint_flat_button_background(ctx, theme, rect, state.with(Interaction::SELECTED, false));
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

        fn build(&mut self, inputs: &mut ctk::BuildInputs<'_, '_, Self>, ctx: &mut PaintCtx<'_, (), u8>) {
            let theme = inputs.current_frame();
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

    fn group_row(id: u64) -> LayerState {
        LayerState {
            id, label: format!("Group {id}"), description: String::new(), selection_layer: false, quick_mask: false,
            can_rename: true, has_thumbnail: false, content_icon: None, can_delete: true, swipe_actions: Vec::new(),
            visible: true, visibility_blocked: false, adjustment_effect: false, opacity: 1.0, selected: false,
            mask_selected: false, content_selected: false, selection_icon: "layer-selection-symbolic",
            load_selection_tooltip: "", editing: false, drawing: false, has_mask: false, mask_enabled: false,
            mask_linked: false, alpha_locked: false, locked: false, relationship: None, right_swipe: None,
            pass_through: false, reference: false, group: true, object: false, can_drop_below: true,
            drag_from_handle: true, drag_from_body: &[], depth: 0, collapsed: false, blend: 0,
            blend_label: String::new(), paint_revision: 0, mask_revision: 0, mask_id: None, fill_color: None, paper: None,
        }
    }

    #[test]
    fn complete_idle_layer_row_has_no_background_quad_and_publishes_its_painted_slots() {
        let row = Rect::new(0.0, 10.0, 280.0, 36.0);
        let layer = group_row(1);
        let mut reported = Vec::new();
        let commands = paint_with(|ctx, theme| {
            let view = LayerRowView::new(row, &layer, &theme.metrics, None, None);
            let hit = view.body.translate(-52.0, -4.0);
            let geometry = view.hit_geometry().at_body(hit);
            assert_eq!(geometry.row, row.translate(-52.0, -4.0));
            assert_eq!(geometry.thumb, view.slots.thumb.translate(-52.0, -4.0));
            assert_eq!(geometry.grip, view.slots.grip.map(|r| r.translate(-52.0, -4.0)));
            view.paint(ctx, theme, &LayerRowInteraction::default(), None, None, false,
                |kind, rect, _| reported.push((kind, rect)));
        });
        assert!(!commands.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { .. })));
        let thumb = LayerRowSlots::for_layer(row, &layer, &crate::CAPY_METRICS).thumb;
        assert!(reported.contains(&(crate::components::ElementKind::Button, thumb)));
        assert!(commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { icon, rect, .. }
            if icon.as_str() == "layer-folder-open-symbolic" && rect.x >= thumb.x && rect.max_x() <= thumb.max_x())));
    }

    #[test]
    fn layer_connections_use_real_order_when_both_endpoints_are_outside_the_visible_slice() {
        let layers = [group_row(1), group_row(2), group_row(3)];
        let list = Rect::new(0.0, 0.0, 280.0, 108.0);
        let clip = LayerConnection { kind: LayerRelationKind::Clip, from: 1, to: 3, depth: 0 };
        let effect = LayerConnection { kind: LayerRelationKind::Effect, ..clip };
        let commands = paint_with(|ctx, theme| paint_layer_connections(ctx, theme, list, &layers, &[clip, effect], 1..2));
        assert_eq!(commands.iter().filter(|cmd| matches!(cmd, DrawCmd::QuadSdf { .. })).count(), 1);
        assert!(!commands.iter().any(|cmd| matches!(cmd, DrawCmd::Icon { .. })));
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
        let mut layer = LayerState { can_drop_below: false, ..group_row(1) };
        let s0 = LayerRowSlots::for_layer(row, &layer, m);
        layer.depth = 1;
        let s1 = LayerRowSlots::for_layer(row, &layer, m);
        assert!((s1.thumb.x - s0.thumb.x - 8.0).abs() < 0.01);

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
