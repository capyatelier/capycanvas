use std::hash::Hash;

use accesskit::{Action, NodeId, Role};
use ctk::a11y::{FocusPriority, labeled_node};
use ctk::{Flex, Interaction, Main, PaintCtx, Span, TextField, TextFieldView, place};
use ctk_scene::{Color, Edges, FillStyle, IconId, Radii, Rect, StrokeAlign, TextAlign, TextTruncate};
pub use layer_ui::LayerRowControl;
use layer_ui::{LayerConnection, LayerDropPosition, LayerRelationKind, LayerState, Localizer, MessageId, NativeCaption};

use crate::CapyMetrics;
use crate::metrics::layers as lm;
use crate::theme::{CapyMenu, CapyTextInput, CapyTheme, LIST_ROW_TINT};

pub const LAYER_TYPE_BADGE_SIZE: f32 = 14.0;
pub const LAYER_TYPE_BADGE_ICON: f32 = 12.0;
pub const LAYER_IMPORT_NOTE_BADGE_SIZE: f32 = 12.0;
pub const LAYER_ROW_COL_GAP: f32 = 4.0;
pub const LAYER_VIS_COL_WIDTH: f32 = 22.0;
pub const LAYER_SEL_COL_WIDTH: f32 = 20.0;
pub const LAYER_LINK_COL_WIDTH: f32 = 16.0;
pub const LAYER_TRAIL_COL_WIDTH: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LayerIconTone { Panel, Row, Blocked }

pub(crate) const GRIP_DIM: f32 = 0.55;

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
    pub ring: (u64, LayerRowControl),
    pub type_badge_icon: Option<&'a str>,
    pub pass_through_icon: Option<&'a str>,
    pub import_note: bool,
    pub state: Interaction,
}

pub fn layer_import_note_badge_rect(thumb: Rect) -> Rect {
    layer_import_note_badge_rect_sized(thumb, LAYER_IMPORT_NOTE_BADGE_SIZE)
}

pub fn layer_import_note_badge_rect_sized(thumb: Rect, size: f32) -> Rect {
    Rect::new(
        thumb.max_x() - size,
        thumb.y,
        size,
        size,
    )
}

pub fn layer_depth_indent(depth: u32) -> f32 {
    (depth as f32 * lm::DEPTH_STEP).min(lm::DEPTH_MAX)
}

pub fn layer_depth_indent_for(depth: u32, m: &CapyMetrics) -> f32 {
    (depth as f32 * m.drawer.layer_depth_step).min(m.drawer.layer_depth_max)
}

pub fn layer_swipe_tone(id: &str) -> super::swipe::SwipeTone {
    match id {
        "delete" => super::swipe::SwipeTone::Destructive,
        "duplicate" => super::swipe::SwipeTone::Strong,
        _ => super::swipe::SwipeTone::Neutral,
    }
}

pub fn layer_rename_box_rect(row_r: Rect, label_r: Rect, m: &CapyMetrics) -> Rect {
    let bh = m.control_height.min(row_r.height - m.spacing.sm).max(lm::RENAME_BOX_MIN_HEIGHT);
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

pub fn layer_edge_span(m: &CapyMetrics) -> Span {
    Span::inset(m.drawer.layer_edge_inset, 0.)
}

pub fn layer_leading_slot(left: f32, m: &CapyMetrics) -> (f32, f32) {
    let inset = match layer_edge_span(m) {
        Span::Fill { before, .. } => before,
        _ => 0.0,
    };
    (left + inset, m.control_height)
}

pub fn layer_leading_icon_center_x(left: f32, m: &CapyMetrics) -> f32 {
    let (x, width) = layer_leading_slot(left, m);
    x + width * 0.5
}

pub struct LayerHeaderSlots {
    pub blend: Rect,
    pub slider: Rect,
    pub toggles: [Rect; 4],
    pub toggle_icon_size: f32,
}

impl LayerHeaderSlots {
    pub fn compute(rect: Rect, m: &CapyMetrics) -> Self {
        let gap = m.spacing.md.min(rect.width);
        let width = (rect.width - gap) * 0.5;
        let (_, btn_sz) = layer_leading_slot(rect.x, m);
        let blend = Rect::new(rect.x, rect.y, width, btn_sz);
        let slider = blend.translate(width + gap, 0.);
        let row2_y = blend.max_y() + m.spacing.xs;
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
        let (_, slot_w) = layer_leading_slot(rect.x, m);
        let rect = place(rect, layer_edge_span(m), Span::FILL);
        let gap = m.spacing.xs;
        let btn_sz = slot_w.min(rect.height).max(lm::FOOTER_BTN_MIN_SIZE);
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
    row_h: f32,
    a: usize,
    b: usize,
) -> (f32, f32) {
    layer_connection_span_sized(kind, list_y, row_h, lm::THUMB_SIZE, a, b)
}

pub fn layer_connection_span_sized(
    kind: LayerConnectionKind,
    list_y: f32,
    row_h: f32,
    thumb_size: f32,
    a: usize,
    b: usize,
) -> (f32, f32) {
    let inset = (row_h - thumb_size) * 0.5;
    match kind {
        LayerConnectionKind::Clip => (
            list_y + a as f32 * row_h + inset,
            list_y + b as f32 * row_h + inset + thumb_size,
        ),
        LayerConnectionKind::Effect => (
            list_y + a as f32 * row_h + inset + thumb_size,
            list_y + b as f32 * row_h + inset,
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
        let fitted = m.fit_layer_row_width(row.width);
        let m = &fitted;
        let (sp, ic, dr) = (m.spacing, m.icon, m.drawer);
        let thumb_sz = dr.layer_thumb_size;
        let thumb = (Main::Fixed(thumb_sz), Span::Center { size: thumb_sz });
        let (_, action_btn) = layer_leading_slot(row.x, m);
        let mut slots = Flex::row().gap(sp.xs).slot(Main::Fixed(action_btn), Span::FILL);
        if !compact { slots = slots.slot(Main::Fixed(action_btn), Span::FILL); }
        let gutter = 3. + sp.xs;
        slots = slots.slot_after(sp.xs + layer_depth_indent_for(layer.depth, m) + gutter, thumb.0, thumb.1);
        let (load, mask, paper, grip) = (!compact && layer.selection_layer, !compact && layer.has_mask,
            !compact && layer.paper.is_some(), !compact && layer.can_drop_below);
        if load { slots = slots.slot(thumb.0, thumb.1); }
        if mask { slots = slots.slot(Main::Fixed(dr.layer_mask_link_width), Span::FILL).slot(thumb.0, thumb.1); }
        if paper { slots = slots.slot(thumb.0, thumb.1); }
        slots = slots.slot_after(sp.xs + sp.md, Main::Fill { min: lm::LABEL_MIN_WIDTH }, Span::FILL)
            .slot(Main::Fixed(ic.chevron), Span::FILL);
        if grip { slots = slots.slot(Main::Fixed(ic.md), Span::FILL); }
        let inner = place(row, layer_edge_span(m), Span::inset(sp.xs, 0.));
        let mut rects = slots.place(inner).map(|(_, r)| r);
        let mut next = || rects.next().unwrap_or(Rect::ZERO);
        Self {
            eye: next(),
            sel: if compact { Rect::ZERO } else { next() },
            thumb: next(),
            load: load.then(&mut next),
            mask: mask.then(|| (next(), next())),
            paper: paper.then(&mut next),
            label: next(),
            lock: next(),
            grip: grip.then(&mut next),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerRowHitGeometry {
    pub row: Rect,
    pub thumb: Rect,
    pub title: Rect,
    pub grip: Option<Rect>,
}

impl LayerRowHitGeometry {
    fn relative_to_row(row: Rect, slots: LayerRowSlots, title: Rect) -> Self {
        Self { row, title, thumb: slots.thumb, grip: slots.grip }.translated(-row.x, -row.y)
    }

    pub fn translated(self, dx: f32, dy: f32) -> Self {
        Self {
            row: self.row.translate(dx, dy), title: self.title.translate(dx, dy), thumb: self.thumb.translate(dx, dy),
            grip: self.grip.map(|r| r.translate(dx, dy)),
        }
    }

    pub fn at_hit(self, hit: Rect) -> Self { self.translated(hit.x, hit.y) }
}

#[derive(Default)]
pub struct LayerRowInteraction {
    pub row: Interaction,
    pub rename: Interaction,
    pub swipe_progress: f32,
    pub lifted: bool,
    controls: [Interaction; 7],
}

impl LayerRowInteraction {
    pub fn set(&mut self, control: LayerRowControl, state: Interaction) { self.controls[control as usize] = state; }
    fn get(&self, control: LayerRowControl) -> Interaction { self.controls[control as usize] }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerA11yKind { Row, Control(LayerRowControl), RenameInput }

#[derive(Clone, Copy)]
pub struct LayerRowSemantics {
    pub list: NodeId, pub row: NodeId, pub rename: NodeId, pub platform: layer_ui::Platform,
}

impl LayerRowSemantics {
    pub fn name(row: NodeId) -> NodeId { ctk::a11y::keyed_node(row.0, "name") }
    pub fn control(row: NodeId, control: LayerRowControl) -> NodeId { ctk::a11y::keyed_node(row.0, ("control", control)) }
}

pub struct LayerRowView<'a> {
    pub row: Rect,
    pub slots: LayerRowSlots,
    pub body: Rect,
    pub title: Rect,
    subtitle_rect: Option<Rect>,
    pub rename_box: Option<Rect>,
    pub layer: &'a LayerState,
    rename: Option<&'a TextField>,
    subtitle: Option<String>,
    import_note_badge_size: f32,
    tile_scale: Option<layer_ui::DrawerScale>,
}

impl<'a> LayerRowView<'a> {
    pub fn new(row: Rect, layer: &'a LayerState, m: &CapyMetrics, rename: Option<&'a TextField>, opacity_override: Option<f32>) -> Self {
        Self::with_mode(row, layer, m, rename, opacity_override, false)
    }
    pub fn with_mode(row: Rect, layer: &'a LayerState, m: &CapyMetrics, rename: Option<&'a TextField>, opacity_override: Option<f32>, compact: bool) -> Self {
        let tile_scale = m.drawer.tile_scale;
        let fitted = m.fit_layer_row_width(row.width);
        let m = &fitted;
        let slots = LayerRowSlots::for_mode(row, layer, m, compact);
        let body = Rect::new(slots.thumb.x, row.y, (row.max_x() - slots.thumb.x).max(lm::BODY_HIT_MIN_WIDTH), row.height);
        let rename_box = rename.map(|_| layer_rename_box_rect(row, slots.label, m));
        let subtitle = (!compact).then(|| layer_row_subtitle(rename.is_some(), opacity_override, &layer.description)).flatten();
        let lh = m.typography.body.line_height;
        let sub_lh = m.typography.sm.line_height;
        let (title_y, subtitle_y) = if subtitle.is_some() {
            if tile_scale.is_some_and(|s| s.factor() > 1.0) {
                let top = row.y + ((row.height - lh - sub_lh) * 0.5).max(0.0);
                (top, top + lh)
            } else {
                (row.y + m.spacing.xs, row.y + lm::SUBTITLE_TOP_OFFSET)
            }
        } else {
            (row.y + (row.height - lh) * 0.5, row.y + lm::SUBTITLE_TOP_OFFSET)
        };
        let title = Rect::new(slots.label.x, title_y, slots.label.width, lh);
        let subtitle_rect = subtitle.as_ref().map(|_| Rect::new(title.x, subtitle_y, title.width, sub_lh));
        Self { row, slots, body, layer, rename, rename_box, title, subtitle, subtitle_rect, import_note_badge_size: m.drawer.layer_import_note_badge_size, tile_scale }
    }

    pub fn wants_thumbnail(&self) -> bool { self.layer.has_thumbnail && !self.layer.adjustment_effect }
    pub fn hit_geometry(&self) -> LayerRowHitGeometry { LayerRowHitGeometry::relative_to_row(self.row, self.slots, self.title) }
    pub fn controls(&self) -> impl Iterator<Item = (LayerRowControl, Rect)> {
        use LayerRowControl as C;
        let s = self.slots;
        let vertical_target = |r: Rect| {
            if let Some(scale) = self.tile_scale && !r.is_empty() {
                let height = (layer_ui::TILE_SIZE * scale.factor()).round().min(self.row.height);
                let top = self.row.y + (self.row.height - height) * 0.5;
                Rect::new(r.x, top, r.width, height)
            } else {
                r
            }
        };
        [Some((C::Visibility, vertical_target(s.eye))), Some((C::Selection, vertical_target(s.sel))), Some((C::Content, s.thumb)), s.load.map(|r| (C::Load, r)),
         s.mask.map(|(r, _)| (C::Link, r)), s.mask.map(|(_, r)| (C::Mask, r)), s.paper.map(|r| (C::Paper, r))]
            .into_iter().flatten().filter(|(_, rect)| !rect.is_empty())
    }

    pub fn declare_accessibility<T, O: Clone>(
        &self, ctx: &mut PaintCtx<'_, T, O>, loc: &Localizer, ids: LayerRowSemantics,
        clip: Rect, owner: O, mut bind: impl FnMut(NodeId, LayerA11yKind),
    ) {
        if !ctx.declares_a11y() { return; }
        let windows = ids.platform == layer_ui::Platform::Windows;
        let layer = self.layer;
        let sy = ctx.scroll_y();
        let visible = |r: Rect| r.translate(0., -sy).intersect(clip);
        let child = |tag| ctk::a11y::keyed_node(ids.row.0, tag);
        let author = |tag| format!("layer-{}-{tag}", layer.id);
        if visible(self.row).is_empty() { return; }
        bind(ids.row, LayerA11yKind::Row);
        ctx.a11y_owned_scrolled(Some(ids.list), ids.row, owner.clone(), self.row, clip, || {
            let mut n = labeled_node(Role::ListItem, format!("layer-row-{}", layer.id), NativeCaption::LayerRow { title: layer.label.clone() }.message(loc), Some(visible(self.row)));
            n.set_selected(layer.selected);
            for action in [Action::Click, Action::ScrollIntoView, Action::Focus, Action::ShowContextMenu] { n.add_action(action); }
            n
        });
        for (control, rect) in self.controls() {
            use LayerRowControl as C;
            let bounds = visible(rect);
            if bounds.is_empty() { continue; }
            let tag = match control { C::Visibility => "visibility", C::Selection => "selection", C::Content => "content",
                C::Load => "load", C::Link => "link", C::Mask => "mask", C::Paper => "paper" };
            let id = LayerRowSemantics::control(ids.row, control);
            bind(id, LayerA11yKind::Control(control));
            ctx.a11y_owned_scrolled(Some(ids.row), id, owner.clone(), rect, clip, || {
                let mut n = labeled_node(Role::Button, author(tag), loc.text(control.label(layer)).as_ref(), Some(bounds));
                if control == C::Link && layer.locked { n.set_disabled(); }
                else { n.add_action(Action::Click); n.add_action(Action::Focus); }
                match control {
                    C::Selection => {
                        if !windows { n.set_selected(layer.selected); }
                        if windows && layer.selected { n.set_state_description(loc.text(MessageId::NATIVE_SEARCH_SELECTED).as_ref()); }
                        if layer.reference { n.set_description(loc.text(MessageId::COMMAND_SELECTION_REFERENCE).as_ref()); }
                    }
                    C::Content | C::Mask => { n.add_action(Action::ShowContextMenu); }
                    C::Paper => if let Some(paper) = &layer.paper { n.set_description(paper.label.as_ref()); },
                    _ => {}
                }
                n
            });
            if control == C::Selection && layer.drawing {
                ctx.a11y_owned_scrolled(Some(id), child("drawing"), owner.clone(), rect, clip, || labeled_node(
                    Role::Image, author("drawing"), loc.text(MessageId::NATIVE_LAYERS_DRAWING_TARGET).as_ref(), Some(bounds)));
            }
        }
        if let (Some(field), Some(rect)) = (self.rename, self.rename_box.filter(|r| !visible(*r).is_empty())) {
            bind(ids.rename, LayerA11yKind::RenameInput);
            let label = loc.text(if layer.group { MessageId::RESOURCES_LAYER_MENU_RENAME_GROUP } else { MessageId::RESOURCES_LAYER_MENU_RENAME_LAYER });
            let bounds = visible(rect);
            ctx.a11y_owned_scrolled(Some(ids.row), ids.rename, owner.clone(), rect, clip, || field.accessibility(author("rename"), &label, bounds, false));
            ctx.a11y_owned_scrolled(Some(ids.rename), ctk::a11y::text_run_id(ids.rename), owner.clone(), rect, clip, || field.text_run(bounds));
            ctx.request_focus(FocusPriority::INLINE_EDIT, ids.rename);
        } else {
            for (tag, rect, label) in [("name", Some(self.title), layer.label.as_str()),
                ("description", self.subtitle_rect, self.subtitle.as_deref().unwrap_or_default())] {
                if let Some(rect) = rect.filter(|r| !visible(*r).is_empty()) {
                    let name_button = windows && tag == "name";
                    if name_button { bind(child(tag), LayerA11yKind::Row); }
                    ctx.a11y_owned_scrolled(Some(ids.row), child(tag), owner.clone(), rect, clip, || {
                        let mut node = labeled_node(if name_button { Role::Button } else { Role::Label }, author(tag), label, Some(visible(rect)));
                        if name_button { node.add_action(Action::Click); node.add_action(Action::Focus); }
                        node
                    });
                }
            }
        }
        let lock = self.slots.lock;
        if let Some(label) = layer_lock_a11y_label(layer, loc) && !visible(lock).is_empty() {
            ctx.a11y_owned_scrolled(Some(ids.row), child("lock"), owner.clone(), lock, clip, || labeled_node(
                Role::Image, author("lock"), &label, Some(visible(lock))));
        }
        if let Some(label) = layer.import_note_label.as_deref() {
            let badge = layer_import_note_badge_rect_sized(self.slots.thumb, self.import_note_badge_size);
            let bounds = visible(badge);
            if !bounds.is_empty() {
                ctx.a11y_owned_scrolled(Some(ids.row), child("import-note"), owner, badge, clip, || labeled_node(
                    Role::Image, author("import-note"), label, Some(bounds)));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint<T, O>(
        &self, ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, loc: Option<&Localizer>, interaction: &LayerRowInteraction,
        thumbnail: Option<u64>, mask_thumbnail: Option<u64>, color_display: super::charts::ColorDisplay,
        mut element: impl FnMut(super::ElementKind, Rect, Option<&str>),
    ) {
        use {LayerIconTone as Tone, LayerRowControl as C, super::ElementKind as E};
        let fitted = theme.fit_layer_row_width(self.row.width);
        let theme = &fitted;
        let (layer, row, slots, ic) = (self.layer, self.row, self.slots, theme.metrics.icon);
        element(E::ListRow, row, Some(&layer.label));
        if let Some(loc) = loc {
            for (control, rect) in self.controls() {
                element(E::Button, rect, Some(&loc.text(control.label(layer))));
            }
        }
        super::list_row::with_dragged_row_opacity(ctx, theme, interaction.lifted, |ctx| {
            let visible = layer.visible && !layer.visibility_blocked;
            paint_layer_icon(ctx, theme, slots.eye, if visible { "layer-eye-symbolic" } else { "layer-eye-hidden-symbolic" },
                ic.md, if layer.visibility_blocked { Tone::Blocked } else { Tone::Row }, interaction.get(C::Visibility));
            if !slots.sel.is_empty() {
                paint_layer_icon(ctx, theme, slots.sel, layer.selection_icon, ic.md,
                    Tone::Row, interaction.get(C::Selection));
            }

            let wants_thumb = self.wants_thumbnail();
            if wants_thumb { element(E::CustomDrawing, slots.thumb, None); }
            let folder_icon = layer.group.then_some(if layer.collapsed { "layer-folder-symbolic" } else { "layer-folder-open-symbolic" });
            paint_layer_thumbnail(ctx, theme, &LayerThumbSpec {
                rect: slots.thumb, texture_id: thumbnail,
                fill_color: layer.fill_color.as_ref().map(|fc| color_display.preview_srgb(fc.color)),
                fallback_icon: (!wants_thumb).then(|| folder_icon.or(layer.content_icon.as_deref())).flatten(),
                editing: layer.content_selected,
                ring: (layer.id, C::Content),
                type_badge_icon: wants_thumb.then(|| folder_icon.or_else(|| (!layer.selection_layer).then_some(layer.content_icon.as_deref()).flatten())).flatten(),
                pass_through_icon: layer.pass_through.then_some("layer-group-pass-through-symbolic"),
                import_note: layer.import_note_label.is_some(),
                state: interaction.get(C::Content),
            });
            if let Some(label) = layer.import_note_label.as_deref() {
                element(E::Icon, layer_import_note_badge_rect_sized(slots.thumb, self.import_note_badge_size), Some(label));
            }
            if let Some(r) = slots.load {
                let icon = "layer-selection-load-symbolic";
                paint_layer_icon(ctx, theme, r, icon, ic.md, Tone::Row, interaction.get(C::Load));
            }
            if let Some((link, mask)) = slots.mask {
                let icon = if layer.mask_linked { "layer-link-symbolic" } else { "layer-unlink-symbolic" };
                paint_layer_icon(ctx, theme, link, icon, ic.xs, Tone::Row, interaction.get(C::Link));
                element(E::CustomDrawing, mask, None);
                paint_layer_mask_thumbnail(ctx, theme, mask, mask_thumbnail, (layer.id, C::Mask), layer.mask_selected, !layer.mask_enabled, interaction.get(C::Mask));
            }
            if let Some(r) = slots.paper {
                paint_paper_tile(ctx, theme, r, None, (layer.id, C::Paper), layer.content_selected && !wants_thumb, interaction.get(C::Paper));
            }
            let grip_alpha = GRIP_DIM * (1.0 - interaction.swipe_progress.clamp(0.0, 1.0));
            if let Some(r) = slots.grip.filter(|_| grip_alpha > 0.0) {
                let ink = theme.palette.view_foreground;
                ctx.declare(r).icon("layer-grip-symbolic", ink.with_alpha(ink.0[3] * grip_alpha), Some(ic.md)).finish();
            }
            if let Some(icon) = layer_lock_icon(layer) {
                ctx.declare(slots.lock).icon(icon, theme.palette.secondary_text, Some(ic.chevron)).finish();
            }
            if let (Some(field), Some(r)) = (self.rename, self.rename_box) {
                TextFieldView { class: CapyTextInput::Field, field, rect: r, state: interaction.rename | Interaction::FOCUSED, placeholder: None, invalid: false }
                    .paint(ctx, theme);
                element(E::TextRun, r, Some(field.text()));
            } else {
                paint_layer_title(ctx, theme, self.title, &layer.label, self.subtitle_rect, self.subtitle.as_deref());
                element(E::TextRun, self.title, Some(&layer.label));
                if let Some(sub) = self.subtitle_rect { element(E::TextRun, sub, self.subtitle.as_deref()); }
            }
        });
    }
}

pub fn layer_lock_icon(layer: &LayerState) -> Option<&'static str> {
    if layer.locked { Some("layer-lock-symbolic") }
    else if layer.position_locked || layer.pixels_locked { Some("layer-partial-lock-symbolic") }
    else if layer.alpha_locked { Some("layer-alpha-lock-symbolic") }
    else { None }
}

pub fn layer_lock_a11y_label(layer: &LayerState, loc: &Localizer) -> Option<String> {
    let mut parts = Vec::new();
    if layer.locked { parts.push(loc.text(MessageId::NATIVE_LAYERS_LOCKED)); }
    if layer.position_locked { parts.push(loc.text(MessageId::NATIVE_LAYERS_POSITION_LOCKED)); }
    if layer.pixels_locked { parts.push(loc.text(MessageId::NATIVE_LAYERS_PIXELS_LOCKED)); }
    if layer.alpha_locked { parts.push(loc.text(MessageId::NATIVE_LAYERS_ALPHA_LOCKED)); }
    (!parts.is_empty()).then(|| parts.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(", "))
}

pub fn paint_layer_connections<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, list: Rect,
    layers: &[LayerState], connections: &[LayerConnection], visible: std::ops::Range<usize>,
) {
    paint_layer_connections_mode(ctx, theme, list, layers, connections, visible, false, |_| 0.0);
}

#[allow(clippy::too_many_arguments)]
pub fn paint_layer_connections_mode<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, list: Rect,
    layers: &[LayerState], connections: &[LayerConnection], visible: std::ops::Range<usize>, compact: bool, offset: impl Fn(usize) -> f32,
) {
    if connections.is_empty() || visible.is_empty() { return; }
    let fitted = theme.fit_layer_row_width(list.width);
    let theme = &fitted;
    let m = &theme.metrics;
    let order: std::collections::HashMap<_, _> = layers.iter().enumerate().map(|(i, l)| (l.id, i)).collect();
    let anchor = &layers[visible.start];
    let row = Rect::new(list.x, list.y + visible.start as f32 * m.layer_row_height, list.width, m.layer_row_height);
    let column = LayerRowSlots::for_mode(row, anchor, m, compact).thumb.x - layer_depth_indent_for(anchor.depth, m);
    for conn in connections {
        let (Some(&a), Some(&b)) = (order.get(&conn.from), order.get(&conn.to)) else { continue; };
        if a >= b || a >= visible.end || b < visible.start { continue; }
        let kind = match conn.kind {
            LayerRelationKind::Clip => LayerConnectionKind::Clip,
            LayerRelationKind::Effect if b == a + 1 => LayerConnectionKind::Effect,
            LayerRelationKind::Effect => continue,
        };
        let (top, bottom) = layer_connection_span_sized(kind, list.y, m.layer_row_height, m.drawer.layer_thumb_size, a, b);
        paint_layer_connection(ctx, theme, kind, column + layer_depth_indent_for(conn.depth, m), top + offset(a), bottom + offset(b));
    }
}

pub(super) fn mix(base: Color, tint: Color, t: f32) -> Color {
    let mut out = base;
    for channel in 0..4 {
        out.0[channel] = base.0[channel] * (1.0 - t) + tint.0[channel] * t;
    }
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
    let [hover, press] = LIST_ROW_TINT;
    let fill = if state.contains(Interaction::SELECTED) {
        theme.state_tint(c.selection, state, 0.0, press)
    } else if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(press)
    } else if state.contains(Interaction::HOVER) {
        c.text.with_alpha(hover)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect)
            .fill(if dragging { fill.with_alpha(fill.0[3] * 0.7) } else { fill })
            .radii(Radii::ZERO)
            .finish();
    }
}

fn tile_background<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, solid: Option<Color>) {
    let (c, inner) = (&theme.palette, rect.inset(Edges::all(1.0)));
    if inner.is_empty() { return; }
    let element = ctx.declare(inner).radii(Radii::uniform(theme.metrics.drawer.layer_thumb_picture_radius()));
    match solid {
        Some(color) => element.fill(color),
        None => element.fill_style(FillStyle::checker(4.0, c.checker_light.0, c.checker_dark.0)),
    }.finish();
}

fn tile_content<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, texture_id: Option<u64>, tint: Color, fill: Option<Color>) {
    let inset = rect.inset(Edges::all(1.0));
    if inset.is_empty() { return; }
    let picture = ctx.declare(inset).radii(Radii::uniform(theme.metrics.drawer.layer_thumb_picture_radius()));
    if let Some(tex) = texture_id {
        picture.image(tex, [0.0, 0.0, 1.0, 1.0], tint).finish();
    } else if let Some(color) = fill {
        picture.fill(color).finish();
    }
}

pub fn paint_selection_ring<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, radius: f32, key: impl Hash, selected: bool) {
    let progress = ctx.transition_value(("selection-ring", key), if selected { 1.0 } else { 0.0 }, Some(theme.metrics.motion.control_state()));
    if progress <= 0.0 { return; }
    let accent = theme.palette.accent;
    ctx.declare(rect).radii(Radii::uniform(radius))
        .stroke(accent.with_alpha(accent.0[3] * progress), 3.0 * progress, 4.0 - 6.0 * progress, StrokeAlign::Outside).finish();
}

fn tile_state<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, key: impl Hash, state: Interaction) {
    let target = CapyTheme::state_amount(state, 0.08, 0.16);
    let alpha = ctx.transition_value(("tile-state", key), target, Some(theme.metrics.motion.control_state()));
    if alpha <= 0.0 { return; }
    ctx.declare(rect).radii(Radii::uniform(theme.metrics.drawer.layer_thumb_radius()))
        .fill(theme.palette.text.with_alpha(alpha)).finish();
}

fn tile_frame<T, O>(ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, ring: impl Hash, editing: bool, state: Interaction) {
    let ink = if editing { theme.palette.accent } else { theme.palette.text.with_alpha(0.10) };
    let radius = theme.metrics.drawer.layer_thumb_radius();
    ctx.declare(rect).radii(Radii::uniform(radius))
        .stroke(ink, 1.0, 0.0, StrokeAlign::Inside).finish();
    paint_selection_ring(ctx, theme, rect, radius, ring, editing || state.is_focus_visible());
}

pub fn paint_layer_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, spec: &LayerThumbSpec<'_>,
) {
    ctx.press_surface(("layer-thumb", spec.ring), spec.rect, spec.state, theme.press(), |ctx, state| {
        let c = &theme.palette;
        let dr = theme.metrics.drawer;
        if let Some(icon) = spec.fallback_icon && spec.texture_id.is_none() && spec.fill_color.is_none() {
            tile_state(ctx, theme, spec.rect, spec.ring, state);
            ctx.declare(spec.rect).icon_id(IconId::intern(icon), c.text, Some(theme.metrics.icon.xl)).finish();
        } else {
            tile_background(ctx, theme, spec.rect, None);
            tile_state(ctx, theme, spec.rect, spec.ring, state);
            tile_content(ctx, theme, spec.rect, spec.texture_id, Color::WHITE, spec.fill_color.map(|rgba| rgba_from_slice(c.text, rgba)));
        }
        tile_frame(ctx, theme, spec.rect, spec.ring, spec.editing, state);
        for (icon, x, ink) in [
            (spec.type_badge_icon, spec.rect.max_x() - dr.layer_type_badge_size, c.text),
            (spec.pass_through_icon, spec.rect.x, c.accent),
        ] {
            let Some(icon) = icon else { continue };
            let badge = Rect::new(x, spec.rect.max_y() - dr.layer_type_badge_size, dr.layer_type_badge_size, dr.layer_type_badge_size);
            ctx.declare(badge).fill(c.text_input_fill).radii(Radii::uniform(2.0)).finish();
            ctx.declare(badge.inset(Edges::all(1.0))).icon_id(IconId::intern(icon), ink, Some(dr.layer_type_badge_icon)).finish();
        }
        if spec.import_note {
            let badge = layer_import_note_badge_rect_sized(spec.rect, dr.layer_import_note_badge_size);
            let ink = if c.dark { c.panel_opaque } else { c.accent_fg };
            ctx.declare(badge)
                .fill(c.warning)
                .circle()
                .finish();
            ctx.declare(badge)
                .text("!", ctk::TypeStyle { size: 9.0, line_height: 9.0, weight: 700.0 }, ink, TextAlign::Center)
                .finish();
        }
    });
}

#[allow(clippy::too_many_arguments)]
pub fn paint_layer_mask_thumbnail<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, texture_id: Option<u64>,
    ring: impl Hash, editing: bool, disabled: bool, state: Interaction,
) {
    ctx.press_surface(("layer-mask", &ring), rect, state, theme.press(), |ctx, state| {
        let c = &theme.palette;
        tile_background(ctx, theme, rect, None);
        tile_state(ctx, theme, rect, &ring, state);
        let tint = if disabled { Color::WHITE.with_alpha(0.45) } else { Color::WHITE };
        let fill = if disabled { c.surface_strip.with_alpha(0.45) } else { c.text.with_alpha(0.72) };
        tile_content(ctx, theme, rect, texture_id, tint, Some(fill));
        if disabled {
            ctx.declare(rect).icon("layer-close-symbolic", c.error.with_alpha(0.85), Some(theme.metrics.drawer.layer_type_badge_icon)).finish();
        }
        tile_frame(ctx, theme, rect, &ring, editing, state);
    });
}

pub fn paint_paper_tile<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, texture_id: Option<u64>,
    ring: impl Hash, editing: bool, state: Interaction,
) {
    ctx.press_surface(("layer-paper", &ring), rect, state, theme.press(), |ctx, state| {
        let c = &theme.palette;
        tile_background(ctx, theme, rect, Some(mix(c.panel_opaque, c.text, 0.14)));
        tile_state(ctx, theme, rect, &ring, state);
        if texture_id.is_some() {
            tile_content(ctx, theme, rect, texture_id, Color::WHITE, None);
        } else {
            ctx.declare(rect).icon("layer-paper-symbolic", c.secondary_text, Some(theme.metrics.icon.sm)).finish();
        }
        tile_frame(ctx, theme, rect, &ring, editing, state);
    });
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
    let [hover, press] = LIST_ROW_TINT;
    let fill = if state.contains(Interaction::PRESSED) {
        c.text.with_alpha(press)
    } else if state.contains(Interaction::HOVER) {
        c.text.with_alpha(hover)
    } else {
        Color::TRANSPARENT
    };
    if fill.0[3] > 0.001 {
        ctx.declare(rect).fill(fill).radii(Radii::ZERO).finish();
    }
    let ink = if state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.45)
    } else {
        c.view_foreground
    };
    let ts = m.typography.body;
    let gap = m.spacing.md;
    let tw = ctx.measure_text(label, ts, Some((rect.width - m.icon.md - m.drawer.layer_edge_inset * 2.0 - gap).max(12.0))).width;
    let total = m.icon.md + gap + tw;
    let start_x = (rect.x + (rect.width - total) * 0.5).max(rect.x + m.drawer.layer_edge_inset);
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

pub fn paint_layer_title<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    title_rect: Rect,
    title: &str,
    subtitle_rect: Option<Rect>,
    subtitle: Option<&str>,
) {
    let c = &theme.palette;
    ctx.declare(title_rect)
        .text(title, theme.metrics.typography.body, c.view_foreground, TextAlign::Start)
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
                .radii(Radii::uniform(theme.metrics.radius.control))
                .finish();
        }
    }
    let color = if state.contains(Interaction::DISABLED) {
        c.secondary_text.with_alpha(0.42)
    } else {
        match tone {
            LayerIconTone::Panel => c.text,
            LayerIconTone::Row => c.view_foreground,
            LayerIconTone::Blocked => c.view_foreground.with_alpha(c.view_foreground.0[3] * 0.35),
        }
    };
    ctx.declare(rect).icon_id(IconId::intern(icon), color, Some(size)).finish();
}

pub struct BubbleCardLayout {
    pub content: Rect,
    pub divider: Rect,
    pub add: Option<(Rect, Rect)>,
    pub add_radii: Radii,
    pub disclosure: Rect,
    pub disclosure_radii: Radii,
    pub chevron: Rect,
    pub icon: Option<Rect>,
    pub label: Rect,
    pub summary: Option<Rect>,
    pub align: TextAlign,
}
impl BubbleCardLayout {
    pub fn compute(body: Rect, full: bool, properties: bool, has_summary: bool, m: &CapyMetrics) -> Self {
        Self::compute_with_summary_lines(body, full, properties, usize::from(has_summary), m)
    }

    fn disclosure_horizontal(body_x: f32, disclosure_x: f32, disclosure_max_x: f32, full: bool, m: &CapyMetrics) -> (f32, Option<f32>, f32, f32) {
        let chevron_x = disclosure_max_x - m.spacing.panel_inset - m.icon.sm;
        let (icon_x, text_x) = if full {
            let icon_x = layer_leading_icon_center_x(body_x, m) - m.icon.md * 0.5;
            (Some(icon_x), icon_x + m.icon.md + m.spacing.sm)
        } else {
            (None, disclosure_x + m.spacing.panel_inset)
        };
        let text_width = (chevron_x - m.spacing.sm - text_x).max(0.0);
        (chevron_x, icon_x, text_x, text_width)
    }

    fn disclosure_summary_lines(
        width: f32,
        full: bool,
        properties: bool,
        disclosure: &layer_ui::PropertyDisclosure,
        m: &CapyMetrics,
    ) -> usize {
        let has_summary = full && !properties && !disclosure.summary.is_empty();
        if has_summary && disclosure.import_note_warning {
            let (_, _, _, avail) = Self::disclosure_horizontal(0.0, 0.0, width, true, m);
            super::charts::wrapped_caption_lines(&disclosure.summary, avail.max(1.0), m.typography.caption, 2)
        } else {
            usize::from(has_summary)
        }
    }

    pub fn disclosure_footer_height(
        width: f32,
        full: bool,
        properties: bool,
        disclosure: &layer_ui::PropertyDisclosure,
        m: &CapyMetrics,
    ) -> f32 {
        let lines = Self::disclosure_summary_lines(width, full, properties, disclosure, m);
        m.drawer.layer_disclosure_footer_height + lines.saturating_sub(1) as f32 * m.typography.caption.line_height
    }

    pub fn for_disclosure(
        body: Rect,
        full: bool,
        properties: bool,
        disclosure: &layer_ui::PropertyDisclosure,
        m: &CapyMetrics,
    ) -> Self {
        Self::for_disclosure_in(body, full, properties, disclosure, Radii::uniform(m.radius.surface), m)
    }

    pub fn for_disclosure_in(
        body: Rect,
        full: bool,
        properties: bool,
        disclosure: &layer_ui::PropertyDisclosure,
        surface_radii: Radii,
        m: &CapyMetrics,
    ) -> Self {
        let lines = Self::disclosure_summary_lines(body.width, full, properties, disclosure, m);
        Self::compute_with_summary_lines_in(body, full, properties, lines, surface_radii, m)
    }

    pub fn compute_with_summary_lines(body: Rect, full: bool, properties: bool, summary_lines: usize, m: &CapyMetrics) -> Self {
        Self::compute_with_summary_lines_in(body, full, properties, summary_lines, Radii::uniform(m.radius.surface), m)
    }

    pub fn compute_with_summary_lines_in(
        body: Rect,
        full: bool,
        properties: bool,
        summary_lines: usize,
        surface_radii: Radii,
        m: &CapyMetrics,
    ) -> Self {
        let extra = summary_lines.saturating_sub(1) as f32 * m.typography.caption.line_height;
        let footer_h = m.drawer.layer_disclosure_footer_height + extra;
        let content = Rect::new(body.x, body.y, body.width, (body.height - footer_h).max(0.));
        let footer = Rect::new(body.x, content.max_y(), body.width, body.height - content.height);
        let divider = Rect::new(footer.x, footer.y, footer.width, 1.0);
        let mut disclosure = Rect::new(footer.x, footer.y + 1.0, footer.width, (footer.height - 1.0).max(0.));
        let add = (!full && !properties).then(|| {
            let rect = Rect::new(disclosure.x, disclosure.y, disclosure.height, disclosure.height);
            disclosure.x += rect.width;
            disclosure.width -= rect.width;
            (rect, place(rect, Span::Center { size: m.icon.md }, Span::Center { size: m.icon.md }))
        });
        let [_, _, br, bl] = surface_radii.0;
        let (add_radii, disclosure_radii) = match add {
            Some((add_rect, _)) => (
                Radii::new(0.0, 0.0, 0.0, bl).clamped(add_rect.width, add_rect.height),
                Radii::new(0.0, 0.0, br, 0.0).clamped(disclosure.width, disclosure.height),
            ),
            None => (
                Radii::ZERO,
                Radii::new(0.0, 0.0, br, bl).clamped(disclosure.width, disclosure.height),
            ),
        };
        let (chevron_x, icon_x, x, width) = Self::disclosure_horizontal(body.x, disclosure.x, disclosure.max_x(), full, m);
        let chevron = Rect::new(chevron_x, disclosure.y + (disclosure.height - m.icon.sm) * 0.5, m.icon.sm, m.icon.sm);
        let icon = icon_x.map(|ix| Rect::new(ix, disclosure.y + (disclosure.height - m.icon.md) * 0.5, m.icon.md, m.icon.md));
        let label_height = m.typography.body.line_height;
        let summary_height = if summary_lines > 0 { m.typography.caption.line_height * summary_lines as f32 } else { 0.0 };
        let y = disclosure.y + (disclosure.height - label_height - summary_height) * 0.5;
        Self { content, divider, add, add_radii, disclosure, disclosure_radii, chevron, icon, label: Rect::new(x, y, width, label_height),
            summary: (summary_lines > 0).then(|| Rect::new(x, y + label_height, width, summary_height)),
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
    paint_layer_footer_button_radii(ctx, theme, rect, icon_rect, icon, Radii::uniform(theme.metrics.radius.control), state);
}

pub fn paint_layer_footer_button_radii<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    rect: Rect,
    icon_rect: Rect,
    icon: &str,
    radii: Radii,
    state: Interaction,
) {
    let ink = super::charts::paint_flat_button_background_radii(ctx, theme, rect, radii, state.with(Interaction::SELECTED, false));
    ctx.declare(icon_rect)
        .icon_id(IconId::intern(icon), ink, Some(theme.metrics.icon.md))
        .finish();
}

pub fn paint_property_disclosure_button<T, O>(
    ctx: &mut PaintCtx<'_, T, O>, theme: &CapyTheme, rect: Rect, chevron: Rect, radii: Radii, open: bool, state: Interaction,
) {
    let ink = super::charts::paint_flat_button_background_radii(ctx, theme, rect, radii, state.with(Interaction::SELECTED, false));
    ctx.declare(chevron)
        .icon_id(IconId::intern("layer-chevron-down-symbolic"), ink, Some(theme.metrics.icon.md))
        .atlas_rotation(if open { 0. } else { 180. })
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
            let line = Rect::new(thumb_x - 5.0, y_top, 2.0, y_bottom - y_top);
            ctx.declare(line)
                .fill(c.relationship)
                .radii(Radii::uniform(1.0))
                .finish();
        }
        LayerConnectionKind::Effect => {
            let x = thumb_x + theme.metrics.drawer.layer_thumb_size * 0.5;
            let color = c.text.with_alpha(0.55);
            let mid = (y_top + y_bottom) * 0.5;
            let glyph = theme.metrics.drawer.layer_type_badge_icon;
            let half_glyph = glyph * 0.5 + 1.0;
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
                x - glyph * 0.5,
                mid - glyph * 0.5,
                glyph,
                glyph,
            );
            ctx.declare(glyph_r)
                .icon("layer-effect-link-symbolic", color, Some(glyph))
                .finish();
        }
    }
}

pub fn paint_layer_drop_hint<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    row_rect: Rect,
    thumb_rect: Rect,
    kind: LayerDropPosition,
) {
    let accent = theme.palette.accent;
    match kind {
        LayerDropPosition::Above => {
            ctx.declare(Rect::new(row_rect.x, row_rect.y, row_rect.width, 2.0))
                .fill(accent)
                .radii(Radii::uniform(1.0))
                .finish();
        }
        LayerDropPosition::Below => {
            ctx.declare(Rect::new(row_rect.x, row_rect.max_y() - 2.0, row_rect.width, 2.0))
                .fill(accent)
                .radii(Radii::uniform(1.0))
                .finish();
        }
        LayerDropPosition::Into => {
            ctx.declare(row_rect)
                .radii(Radii::ZERO)
                .stroke(accent, 2.0, 0.0, StrokeAlign::Inside)
                .finish();
        }
        LayerDropPosition::Attach => {
            let radii = Radii::uniform(theme.metrics.drawer.layer_thumb_radius());
            ctx.declare(thumb_rect)
                .radii(radii)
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
    let inset = theme.metrics.spacing.sm;
    let rect = Rect::new(rect.x + inset, rect.y, (rect.width - inset * 2.0).max(0.0), rect.height);
    let style = theme.with_opaque_panels().popup_menu_style(CapyMenu::Context, None);
    let pad_x = style.item_pad_x;
    let line_h = style.text.line_height;
    let text_w = ctx.measure_text(label, style.text, None).width.ceil();
    let width = (text_w + pad_x * 2.0).min(rect.width).max(pad_x * 2.0);
    let height = (line_h + style.pad_y * 2.0).min(rect.height).max(line_h);
    let pill = Rect::new(rect.x, rect.y + (rect.height - height) * 0.5, width, height);
    let radius = style.surface.radius.min(pill.width.min(pill.height) * 0.5);
    ctx.declare(pill)
        .shape(style.surface_shape)
        .radius(radius)
        .fill(style.surface.tint)
        .border(style.surface.border)
        .shadow(style.surface.shadow)
        .finish();
    let text_r = Rect::new(pill.x + pad_x, pill.y + (pill.height - line_h) * 0.5, (pill.width - pad_x * 2.0).max(0.0), line_h);
    ctx.declare(text_r)
        .text(label, style.text, style.text_color, TextAlign::Start)
        .text_truncate(TextTruncate::Ellipsis)
        .max_lines(Some(1))
        .finish();
}

#[cfg(test)]
mod tests {
    use ctk::{Components, Interaction, PaintCtx, SceneAssembly};
    use ctk_scene::{DrawCmd, Radii, Rect, StrokeAlign, TransformTree};

    use super::*;

    fn paint_scene_with<F: FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme)>(f: F) -> SceneAssembly<(), u8> {
        super::super::paint_scene(&CapyTheme::dark_default(), [400.0, 400.0], f)
    }

    fn paint_with<F: FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme)>(f: F) -> Vec<DrawCmd> {
        paint_scene_with(f).list.commands
    }

    fn group_row(id: u64) -> LayerState {
        LayerState {
            id, label: format!("Group {id}"), description: String::new(), selection_layer: false, quick_mask: false,
            can_rename: true, has_thumbnail: false, content_icon: None, can_delete: true, swipe_actions: Vec::new(),
            visible: true, visibility_blocked: false, adjustment_effect: false, opacity: 1.0, selected: false,
            mask_selected: false, content_selected: false, selection_icon: "layer-selection-symbolic",
            load_selection_tooltip: "", editing: false, drawing: false, has_mask: false, mask_enabled: false,
            mask_linked: false, alpha_locked: false, locked: false, position_locked: false, pixels_locked: false, relationship: None, right_swipe: None,
            pass_through: false, reference: false, group: true, object: false, can_drop_below: true, bottom_paper: false,
            drag_from_handle: true, drag_from_body: &[], depth: 0, collapsed: false, blend: 0,
            blend_label: String::new(), paint_revision: 0, mask_revision: 0, mask_id: None, fill_color: None, paper: None,
            import_note_label: None,
        }
    }

    #[test]
    fn row_lock_icon_and_a11y_label_cover_solid_hollow_alpha_and_combinations() {
        let loc = Localizer::shared(layer_ui::UiLanguage::English);
        let cases = [
            ((false, false, false, false), None, None),
            ((true, false, false, false), Some("layer-lock-symbolic"), Some("Editing locked")),
            ((false, true, false, false), Some("layer-partial-lock-symbolic"), Some("Position locked")),
            ((false, false, true, false), Some("layer-partial-lock-symbolic"), Some("Pixels locked")),
            ((false, true, true, false), Some("layer-partial-lock-symbolic"), Some("Position locked, Pixels locked")),
            ((false, true, false, true), Some("layer-partial-lock-symbolic"), Some("Position locked, Alpha locked")),
            ((false, false, false, true), Some("layer-alpha-lock-symbolic"), Some("Alpha locked")),
            ((true, true, true, true), Some("layer-lock-symbolic"), Some("Editing locked, Position locked, Pixels locked, Alpha locked")),
        ];
        for ((locked, position_locked, pixels_locked, alpha_locked), icon, a11y) in cases {
            let layer = LayerState { locked, position_locked, pixels_locked, alpha_locked, ..group_row(1) };
            assert_eq!(layer_lock_icon(&layer), icon);
            assert_eq!(layer_lock_a11y_label(&layer, &loc).as_deref(), a11y);
            let commands = paint_with(|ctx, theme| {
                let view = LayerRowView::new(Rect::new(0.0, 0.0, 280.0, 36.0), &layer, &theme.metrics, None, None);
                view.paint(ctx, theme, Some(&loc), &LayerRowInteraction::default(), None, None, crate::components::charts::ColorDisplay::SDR, |_, _, _| {});
            });
            let painted = commands.iter().find_map(|c| match c {
                DrawCmd::Icon { icon, .. } if matches!(icon.as_str(), "layer-lock-symbolic" | "layer-partial-lock-symbolic" | "layer-alpha-lock-symbolic") => Some(icon.as_str()),
                _ => None,
            });
            assert_eq!(painted, icon);
        }
    }

    #[test]
    fn complete_idle_layer_row_has_no_background_quad_and_publishes_its_painted_slots() {
        let row = Rect::new(0.0, 10.0, 280.0, 36.0);
        let layer = group_row(1);
        let mut reported = Vec::new();
        let commands = paint_with(|ctx, theme| {
            let view = LayerRowView::new(row, &layer, &theme.metrics, None, None);
            let hit = view.row.translate(-52.0, -4.0);
            let geometry = view.hit_geometry().at_hit(hit);
            assert_eq!(geometry.row, row.translate(-52.0, -4.0));
            assert_eq!(geometry.thumb, view.slots.thumb.translate(-52.0, -4.0));
            assert_eq!(geometry.grip, view.slots.grip.map(|r| r.translate(-52.0, -4.0)));
            view.paint(ctx, theme, Some(&Localizer::shared(layer_ui::UiLanguage::English)), &LayerRowInteraction::default(), None, None, crate::components::charts::ColorDisplay::SDR,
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
    fn drag_ghost_uses_menu_surface_fitted_to_words_and_dragged_row_has_no_blue_frame() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(20.0, 40.0, 220.0, 44.0);
        let dragged_row = paint_with(|ctx, t| paint_layer_row_frame(ctx, t, rect, true, Interaction::SELECTED));
        assert!(!dragged_row.iter().any(|cmd| matches!(cmd, DrawCmd::StrokeQuad { .. })), "no blue border around dragged layer row");

        let ghost = paint_with(|ctx, t| paint_layer_drag_ghost(ctx, t, rect, "Paint"));
        let style = theme.with_opaque_panels().popup_menu_style(CapyMenu::Context, None);
        assert!(!ghost.iter().any(|cmd| matches!(cmd, DrawCmd::Popover { .. } | DrawCmd::GlassPanel { .. })), "drag label paints no moving glass");
        assert!(ghost.iter().any(|cmd| matches!(cmd, DrawCmd::ShadowSdf { blur_radius, .. } if *blur_radius == style.surface.shadow.blur_radius)), "drag label keeps the menu shadow");
        let quad = ghost.iter().find_map(|cmd| if let DrawCmd::QuadSdf { rect, radii, shape, fill, border_color, .. } = cmd {
            Some((*rect, *radii, *shape, *fill, *border_color))
        } else { None }).expect("drag ghost paints an opaque menu surface");
        assert!(quad.0.width < rect.width, "width fits the words: {:?}", quad.0);
        assert!(quad.1.0[0] > 0.0 && quad.2 == style.surface_shape, "menu surface has rounded squircle corners");
        assert_eq!(quad.3, style.surface.tint.0, "drag label uses the opaque menu fill");
        assert_eq!(quad.3[3], 1.0, "drag label fill is opaque");
        assert_ne!(quad.4, theme.palette.accent.with_alpha(0.7).0, "no blue border on drag label");
        let text = ghost.iter().find_map(|cmd| if let DrawCmd::TextRun(run) = cmd { Some(run) } else { None }).expect("drag label text");
        assert_eq!(text.color, style.text_color.0, "drag label text is opaque menu text");
        assert_eq!(text.color[3], 1.0, "drag label text alpha is opaque");

        let layer = LayerState { has_thumbnail: true, group: false, ..group_row(7) };
        let normal = paint_scene_with(|ctx, t| {
            let view = LayerRowView::new(rect, &layer, &t.metrics, None, None);
            view.paint(ctx, t, None, &LayerRowInteraction::default(), Some(5), None, crate::components::charts::ColorDisplay::SDR, |_, _, _| {});
        });
        let dragged = paint_scene_with(|ctx, t| {
            let view = LayerRowView::new(rect, &layer, &t.metrics, None, None);
            view.paint(ctx, t, None, &LayerRowInteraction { lifted: true, ..Default::default() }, Some(5), None, crate::components::charts::ColorDisplay::SDR, |_, _, _| {});
        });
        let set_lifted = paint_scene_with(|ctx, t| {
            use crate::components::brush_library::{LibraryRow, RowCue, RowLead, RowTrailing};
            let mut row = LibraryRow::new(rect, RowLead::Icon("brush"), "Pen", Interaction::PRESSED);
            row.trailing = RowTrailing::Note("12");
            row.cue = RowCue::Lifted;
            row.paint(ctx, t, 9u32);
        });
        let dim = theme.metrics.form.drag_source_opacity;
        assert!(!normal.list.commands.is_empty());
        assert!(normal.list.commands.iter().all(|cmd| normal.effects.effective_opacity(cmd.effect()) == 1.0));
        assert!(!dragged.list.commands.is_empty());
        assert!(dragged.list.commands.iter().all(|cmd| (dragged.effects.effective_opacity(cmd.effect()) - dim).abs() < 1e-6),
            "every dragged layer row content command uses drag_source_opacity");
        assert!(set_lifted.list.commands.iter().any(|cmd| matches!(cmd, DrawCmd::QuadSdf { .. })
            && set_lifted.effects.effective_opacity(cmd.effect()) == 1.0), "lifted set row frame stays full opacity");
        let set_content_opacities: Vec<_> = set_lifted.list.commands.iter()
            .filter(|cmd| !matches!(cmd, DrawCmd::QuadSdf { .. }))
            .map(|cmd| set_lifted.effects.effective_opacity(cmd.effect()))
            .collect();
        assert!(!set_content_opacities.is_empty());
        assert!(set_content_opacities.iter().all(|&op| (op - dim).abs() < 1e-6),
            "lifted set row contents use the same drag_source_opacity");
    }

    #[test]
    fn only_library_rows_brushes_and_tool_set_chips_reflect_menu_open_state() {
        use crate::components::brush_library::{ChipFace, LibraryRow, RowLead};
        use crate::components::controls::{BrushPreviewRowSpec, ToolSetChoice, paint_brush_preview_row};
        use crate::CapyButton;
        let rect = Rect::new(0.0, 0.0, 180.0, 36.0);

        for (state, dragging) in [(Interaction::NONE, false), (Interaction::SELECTED, false), (Interaction::SELECTED, true)] {
            assert_eq!(
                paint_with(|ctx, t| paint_layer_row_frame(ctx, t, rect, dragging, state)),
                paint_with(|ctx, t| paint_layer_row_frame(ctx, t, rect, dragging, state | Interaction::MENU_OPEN)),
                "Layers row draws identically with MENU_OPEN"
            );
        }
        for class in [CapyButton::Standard, CapyButton::Secondary, CapyButton::Ghost, CapyButton::ListRow, CapyButton::Chip] {
            assert_eq!(
                paint_with(|ctx, t| { ctk::Button::new(class, rect).label("File").state(Interaction::NONE).paint(ctx, t); }),
                paint_with(|ctx, t| { ctk::Button::new(class, rect).label("File").state(Interaction::MENU_OPEN).paint(ctx, t); }),
                "ordinary button {class:?} draws identically with MENU_OPEN"
            );
        }

        assert_ne!(
            paint_with(|ctx, t| { LibraryRow::new(rect, RowLead::Icon("brush"), "Pencil", Interaction::NONE).paint(ctx, t, 1u32); }),
            paint_with(|ctx, t| { LibraryRow::new(rect, RowLead::Icon("brush"), "Pencil", Interaction::MENU_OPEN).paint(ctx, t, 1u32); }),
            "library set row draws pressed look with MENU_OPEN"
        );
        assert_ne!(
            paint_with(|ctx, t| ChipFace::Name("Pencil").paint(ctx, t, 2u32, rect, Interaction::NONE)),
            paint_with(|ctx, t| ChipFace::Name("Pencil").paint(ctx, t, 2u32, rect, Interaction::MENU_OPEN)),
            "narrow library chip draws pressed look with MENU_OPEN"
        );
        let brush = |state| BrushPreviewRowSpec {
            key: 3, rect: Rect::new(0.0, 0.0, 180.0, 54.0), icon: "brush", label: "G-Pen", swatch: None,
            erase_cutout: false, changed: false, unavailable: false, state, library: None,
        };
        assert_ne!(
            paint_with(|ctx, t| { paint_brush_preview_row(ctx, t, brush(Interaction::NONE)); }),
            paint_with(|ctx, t| { paint_brush_preview_row(ctx, t, brush(Interaction::MENU_OPEN)); }),
            "brush preview row draws pressed look with MENU_OPEN"
        );
        let item = layer_ui::ToolSetItem {
            enabled: true, disabled_reason: None, tooltip: None, label: "Pencil".into(), icon: "brush",
            action: layer_ui::UiAction::SelectBrush { id: 1 }, tap_action: None, selected: false, preview: None, changed: false,
        };
        let view = layer_ui::ToolSetView { groups: vec![item.clone()], subtools: vec![item], ..Default::default() };
        let mounted = crate::components::controls::ToolSetMounted::new(
            Rect::new(0.0, 0.0, 240.0, 200.0), layer_ui::Panel::Brushes,
            view.presentation(layer_ui::Panel::Brushes, false, None),
            &CapyTheme::dark_default().metrics, |_, _| 60.0,
        );
        let mut chip = None;
        mounted.visit_sets(0.0, false, &CapyTheme::dark_default().metrics, |part| {
            if let crate::components::controls::ToolSetPart::Choice(c) = part { chip = Some(c); }
        });
        let chip: ToolSetChoice<'_> = chip.unwrap();
        assert_ne!(
            paint_with(|ctx, t| chip.paint(ctx, t, Interaction::NONE, None, |_, _, _| {})),
            paint_with(|ctx, t| chip.paint(ctx, t, Interaction::MENU_OPEN, None, |_, _, _| {})),
            "Tool Set chip draws pressed look with MENU_OPEN"
        );
    }

    #[test]
    fn thumbnail_editing_outline_is_3px_accent_inset_neg2_and_independent_of_row_selection() {
        let cmds = paint_with(|ctx, t| {
            paint_layer_thumbnail(ctx, t, &LayerThumbSpec {
                rect: Rect::new(10.0, 4.0, lm::THUMB_SIZE, lm::THUMB_SIZE),
                texture_id: Some(7),
                fill_color: None,
                fallback_icon: None,
                editing: true,
                ring: (1, LayerRowControl::Content),
                type_badge_icon: Some("layer-folder-symbolic"),
                pass_through_icon: None,
                import_note: false,
                state: Interaction::default(),
            });
        });
        let stroke = cmds.iter().find_map(|c| match c {
            DrawCmd::StrokeQuad { width, offset, align: align @ StrokeAlign::Outside, color, .. } => Some((*width, *offset, *align, *color)),
            _ => None,
        }).expect("editing accent stroke");
        assert_eq!(stroke.0, 3.0);
        assert_eq!(stroke.1, -2.0);
        assert_eq!(stroke.2, StrokeAlign::Outside);
        assert_eq!(stroke.3, CapyTheme::dark_default().palette.accent.0);
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Image { texture_id: 7, radii, rect, .. }
            if *radii == Radii::uniform(14.0) && rect.width == lm::THUMB_SIZE - 2.0)), "the picture is cut to GTK's 14 px squircle");
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::StrokeQuad { rect, radii, shape: ctk_scene::ShapeKind::Squircle, width, align: StrokeAlign::Inside, .. }
            if *radii == Radii::uniform(15.0) && *width == 1.0 && rect.width == lm::THUMB_SIZE)),
            "the frame is GTK's 1 px ring on a 15 px squircle");
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-folder-symbolic")));
    }

    #[test]
    fn thumbnail_checker_and_picture_stay_inside_a_border_ring_drawn_on_top() {
        let rect = Rect::new(10.0, 4.0, lm::THUMB_SIZE, lm::THUMB_SIZE);
        let cmds = paint_with(|ctx, t| paint_layer_mask_thumbnail(ctx, t, rect, Some(3), 1u8, false, false, Interaction::default()));
        let index = |found: &dyn Fn(&DrawCmd) -> bool| cmds.iter().position(found);
        let checker = index(&|c| matches!(c, DrawCmd::FillQuad(quad) if quad.rect == rect.inset(Edges::all(1.0)) && quad.radii == Radii::uniform(lm::THUMB_PICTURE_RADIUS)));
        let picture = index(&|c| matches!(c, DrawCmd::Image { texture_id: 3, .. }));
        let ring = index(&|c| matches!(c, DrawCmd::StrokeQuad { rect: r, width, align: StrokeAlign::Inside, radii, color, .. }
            if *r == rect && *width == 1.0 && *radii == Radii::uniform(lm::THUMB_RADIUS) && *color == CapyTheme::dark_default().palette.text.with_alpha(0.10).0));
        assert!(matches!((checker, picture, ring), (Some(a), Some(b), Some(c)) if a < b && b < c), "{checker:?} {picture:?} {ring:?}");
    }

    #[test]
    fn thumbnail_hover_and_press_tint_the_squircle_background_without_a_hover_stroke() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(10.0, 4.0, lm::THUMB_SIZE, lm::THUMB_SIZE);
        for (state, alpha) in [(Interaction::HOVER, 0.08), (Interaction::HOVER | Interaction::PRESSED, 0.16)] {
            let cmds = paint_with(|ctx, t| paint_layer_mask_thumbnail(ctx, t, rect, Some(3), 1u8, false, false, state));
            assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect: r, fill, .. } if *r == rect && *fill == theme.palette.text.with_alpha(alpha).0)));
            assert_eq!(cmds.iter().filter(|c| matches!(c, DrawCmd::StrokeQuad { .. })).count(), 1, "only the border ring");
        }
    }

    #[test]
    fn row_icon_hover_uses_the_dock_button_control_radius() {
        let theme = CapyTheme::dark_default();
        let rect = Rect::new(6.0, 2.0, 26.0, 36.0);
        let cmds = paint_with(|ctx, t| paint_layer_icon(ctx, t, rect, "layer-eye-symbolic", 16.0, LayerIconTone::Row, Interaction::HOVER));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { rect: r, radii, .. } if *r == rect && *radii == Radii::uniform(theme.metrics.radius.control))));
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
        for kind in [LayerDropPosition::Above, LayerDropPosition::Below, LayerDropPosition::Into, LayerDropPosition::Attach] {
            let cmds = paint_with(|ctx, t| paint_layer_drop_hint(ctx, t, row, thumb, kind));
            assert!(!cmds.is_empty());
        }
    }

    #[test]
    fn swipe_actions_are_text_only_on_gtk_fills_and_clip_to_the_revealed_width() {
        let tray = crate::components::swipe::SwipeTray::new(Rect::new(0.0, 0.0, 300.0, 36.0), 216.0, 100.0, 3);
        assert_eq!((tray.slot(2), tray.visible_slot(1)), (Rect::new(228.0, 0.0, 72.0, 36.0), Rect::new(200.0, 0.0, 28.0, 36.0)));
        let cmds = paint_with(|ctx, t| tray.paint(ctx, t, 2, "Delete", layer_swipe_tone("delete"), Interaction::default()));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::QuadSdf { fill, .. } if *fill == Color::rgba(192.0 / 255.0, 28.0 / 255.0, 40.0 / 255.0, 1.0).0)));
        assert!(cmds.iter().any(|c| matches!(c, DrawCmd::TextRun(run) if run.text.as_ref() == "Delete")));
        assert!(!cmds.iter().any(|c| matches!(c, DrawCmd::Icon { .. })));
    }

    #[test]
    fn depth_indent_single_indent_slots() {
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
    }

    #[test]
    fn clip_line_clears_selected_thumbnail_border_by_2px_and_left_neighbor_at_every_depth_and_layout() {
        let list = Rect::new(0.0, 0.0, 242.0, 120.0);
        for scale in [None, Some(layer_ui::DrawerScale::from_factor(1.25))] {
            let theme = CapyTheme::dark_default().for_drawer(scale);
            let m = &theme.metrics;
            for compact in [false, true] {
                for depth in 0..=4 {
                    let mut clipped = LayerState { depth, selected: true, content_selected: true, ..group_row(1) };
                    clipped.group = false;
                    let mut base = LayerState { depth, ..group_row(2) };
                    base.group = false;
                    let layers = [clipped, base];
                    let conn = LayerConnection { kind: LayerRelationKind::Clip, from: 1, to: 2, depth };
                    let row = Rect::new(list.x, list.y, list.width, m.layer_row_height);
                    let slots = LayerRowSlots::for_mode(row, &layers[0], m, compact);
                    let left_neighbor = if compact { slots.eye } else { slots.sel };
                    let cmds = paint_with(|ctx, _| {
                        paint_layer_connections_mode(ctx, &theme, list, &layers, &[conn], 0..2, compact, |_| 0.0);
                        let view = LayerRowView::with_mode(row, &layers[0], m, None, None, compact);
                        view.paint(ctx, &theme, None, &LayerRowInteraction::default(), None, None, crate::components::charts::ColorDisplay::SDR, |_, _, _| {});
                    });
                    let clip_rect = cmds.iter().find_map(|c| match c {
                        DrawCmd::QuadSdf { rect, fill, .. } if *fill == theme.palette.relationship.0 => Some(*rect),
                        _ => None,
                    }).expect("clip line quad");
                    let border_left = cmds.iter().find_map(|c| match c {
                        DrawCmd::StrokeQuad { rect, width, offset, align: StrokeAlign::Outside, color, .. }
                            if *color == theme.palette.accent.0 => Some(rect.x - (*offset + *width)),
                        _ => None,
                    }).expect("selected thumbnail accent stroke");
                    assert!((clip_rect.width - 2.0).abs() < 0.01);
                    assert!((border_left - clip_rect.max_x() - 2.0).abs() < 0.01,
                        "compact={compact} depth={depth} scale={scale:?}: gap={}", border_left - clip_rect.max_x());
                    assert!(clip_rect.x - left_neighbor.max_x() >= 2.0 - 0.01,
                        "compact={compact} depth={depth} scale={scale:?}: left_gap={}", clip_rect.x - left_neighbor.max_x());
                }
            }
        }
    }

    #[test]
    fn thumbnail_import_note_renders_amber_circle_badge_in_light_and_dark() {
        for dark in [false, true] {
            let theme = if dark { CapyTheme::dark_default() } else { CapyTheme::light_default() };
            let thumb = Rect::new(10.0, 4.0, lm::THUMB_SIZE, lm::THUMB_SIZE);
            let asm = super::super::paint_scene(&theme, [400.0, 400.0], |ctx: &mut PaintCtx<'_, (), u8>, t| {
                paint_layer_thumbnail(ctx, t, &LayerThumbSpec {
                    rect: thumb,
                    texture_id: Some(7),
                    fill_color: None,
                    fallback_icon: None,
                    editing: false,
                    ring: (1, LayerRowControl::Content),
                    type_badge_icon: Some("layer-folder-symbolic"),
                    pass_through_icon: None,
                    import_note: true,
                    state: Interaction::default(),
                });
            });
            let badge = layer_import_note_badge_rect(thumb);
            assert!(asm.list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::QuadSdf { rect, fill, shape: ctk_scene::ShapeKind::Circle, .. }
                    if *rect == badge && *fill == theme.palette.warning.0
            )));
            assert!(asm.list.commands.iter().any(|c| matches!(
                c,
                DrawCmd::TextRun(run) if run.text.as_ref() == "!" && run.rect == badge
            )));
        }
    }

    #[test]
    fn layer_thumbnails_masks_and_paper_tiles_shrink_on_contact_and_skip_disabled_and_reduced_motion() {
        use ctk::{CompositorMotionState, PodDamageTracker};
        let theme = CapyTheme::dark_default();
        let r0 = Rect::new(10.0, 4.0, lm::THUMB_SIZE, lm::THUMB_SIZE);
        let r1 = Rect::new(60.0, 4.0, lm::THUMB_SIZE, lm::THUMB_SIZE);
        let r2 = Rect::new(110.0, 4.0, lm::THUMB_SIZE, lm::THUMB_SIZE);

        let run = |state: Interaction, reduced: bool| {
            let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            comps.set_reduced_motion(reduced);
            comps.push(super::super::PaintComp::new(move |ctx: &mut PaintCtx<'_, (), u8>, t: &CapyTheme| {
                paint_layer_thumbnail(ctx, t, &LayerThumbSpec {
                    rect: r0, texture_id: Some(7), fill_color: None, fallback_icon: None,
                    editing: false, ring: (1, LayerRowControl::Content), type_badge_icon: None,
                    pass_through_icon: None, import_note: false, state,
                });
                paint_layer_mask_thumbnail(ctx, t, r1, Some(8), (1, LayerRowControl::Mask), false, false, state);
                paint_paper_tile(ctx, t, r2, None, (1, LayerRowControl::Paper), false, state);
            }));
            let mut asm = SceneAssembly::new(TransformTree::new(), [200.0, 80.0], 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            comps.build_selected(&theme, ([200.0, 80.0], 1.0), 10_000_000, &mut asm.splice_target(), |_| true, |_, _, _| {});
            let mut motion = CompositorMotionState::new();
            let (scene, _) = asm.finalize([200.0, 80.0], 1, true, 10_000_000, &mut PodDamageTracker::new(), &mut motion);
            (scene, motion)
        };

        let (scene, motion) = run(Interaction::CONTACT, false);
        let want = theme.press().scale_for(r0);
        assert_eq!(motion.declared_scales().len(), 3);
        assert!(motion.declared_scales().iter().all(|d| (d.target - want).abs() < 1e-5));
        for decl in motion.declared_scales() {
            assert_eq!(scene.transforms.world_scale(decl.transform), [want, want]);
        }

        let (_, disabled) = run(Interaction::CONTACT | Interaction::DISABLED, false);
        assert!(disabled.declared_scales().is_empty());

        let (_, reduced) = run(Interaction::CONTACT, true);
        assert!(reduced.declared_scales().is_empty());
    }

    #[test]
    fn disclosure_icon_centres_on_shared_leading_layer_icon_column() {
        use crate::components::panel_layout::LayerPanelLayout;
        use layer_ui::{DrawerScale, HeaderSize, TileStyle};
        let base = crate::CAPY_METRICS;
        let cases = [
            ("unscaled", base),
            ("toolbar-small", base.for_drawer(DrawerScale::from_tile_height(TileStyle::Small.size()[1]))),
            ("toolbar-medium", base.for_drawer(DrawerScale::from_tile_height(TileStyle::Medium.size()[1]))),
            ("toolbar-large", base.for_drawer(DrawerScale::from_tile_height(TileStyle::Large.size()[1]))),
            ("header-36", base.for_drawer(DrawerScale::from_tile_height(HeaderSize::Small.tile()))),
            ("header-48", base.for_drawer(DrawerScale::from_tile_height(HeaderSize::Medium.tile()))),
            ("header-60", base.for_drawer(DrawerScale::from_tile_height(HeaderSize::Large.tile()))),
        ];
        let layer = group_row(1);
        for (name, m) in cases {
            let width = m.drawer.tile_scale.map_or(280.0, DrawerScale::layers_drawer_width);
            let body = Rect::new(12.0, 24.0, width, 480.0);
            for properties in [false, true] {
                let card = BubbleCardLayout::compute(body, true, properties, !properties, &m);
                let panel = LayerPanelLayout::new(card.content, false, &m);
                let header = LayerHeaderSlots::compute(panel.header.unwrap(), &m);
                let footer = LayerFooterSlots::compute(panel.footer.unwrap(), 3, &m);
                let row = LayerRowSlots::for_layer(Rect::new(panel.list.x, panel.list.y, panel.list.width, m.layer_row_height), &layer, &m);
                let center_x = |r: Rect| r.x + r.width * 0.5;
                let expected = layer_leading_icon_center_x(body.x, &m);
                let disc_icon = card.icon.expect("full card disclosure icon");
                assert!((center_x(disc_icon) - expected).abs() < 1e-4, "{name}/{properties}: disclosure icon");
                assert!((center_x(footer.buttons[0].1) - center_x(disc_icon)).abs() < 1e-4, "{name}/{properties}: footer icon vs disclosure");
                assert!((center_x(header.toggles[0]) - center_x(disc_icon)).abs() < 1e-4, "{name}/{properties}: header toggle vs disclosure");
                assert!((center_x(row.eye) - center_x(disc_icon)).abs() < 1e-4, "{name}/{properties}: row eye vs disclosure");
                assert_eq!(card.label.x, disc_icon.max_x() + m.spacing.sm, "{name}/{properties}: label follows icon");
            }
        }
    }

    #[test]
    fn disclosure_and_compact_add_fill_corners_match_divider_neighbour_and_surface() {
        use layer_ui::{DrawerScale, HeaderSize, TileStyle};
        let base_theme = CapyTheme::dark_default();
        let cases = [
            ("bubble", None),
            ("toolbar-small", Some(DrawerScale::from_tile_height(TileStyle::Small.size()[1]))),
            ("toolbar-medium", Some(DrawerScale::from_tile_height(TileStyle::Medium.size()[1]))),
            ("toolbar-large", Some(DrawerScale::from_tile_height(TileStyle::Large.size()[1]))),
            ("header-36", Some(DrawerScale::from_tile_height(HeaderSize::Small.tile()))),
            ("header-48", Some(DrawerScale::from_tile_height(HeaderSize::Medium.tile()))),
            ("header-60", Some(DrawerScale::from_tile_height(HeaderSize::Large.tile()))),
        ];
        fn quad_radii(
            theme: &CapyTheme,
            paint: impl FnOnce(&mut PaintCtx<'_, (), u8>, &CapyTheme),
        ) -> Option<(Radii, ctk_scene::ShapeKind)> {
            super::super::paint_scene(theme, [600.0, 600.0], paint).list.commands.into_iter().find_map(|cmd| match cmd {
                DrawCmd::QuadSdf { radii, shape, .. } => Some((radii, shape)),
                _ => None,
            })
        }
        for (name, scale) in cases {
            let theme = base_theme.for_drawer(scale);
            let m = &theme.metrics;
            let r = m.radius.surface;
            let body = Rect::new(0.0, 0.0, 320.0, 480.0);
            for properties in [false, true] {
                let layout = BubbleCardLayout::compute(body, true, properties, !properties, m);
                assert_eq!(layout.disclosure_radii, Radii::new(0.0, 0.0, r, r), "{name}/{properties}");
                for state in [Interaction::HOVER, Interaction::PRESSED] {
                    let (painted, shape) = quad_radii(&theme, move |ctx, t| {
                        paint_property_disclosure_button(ctx, t, layout.disclosure, layout.chevron, layout.disclosure_radii, properties, state);
                    }).expect("painted disclosure fill");
                    assert_eq!(painted, Radii::new(0.0, 0.0, r, r), "{name}/{properties}/{state:?}");
                    assert_eq!(shape, ctk_scene::ShapeKind::Squircle);
                }
            }
        }
        let m = &base_theme.metrics;
        let r = m.radius.surface;
        let compact = BubbleCardLayout::compute(Rect::new(0.0, 0.0, 240.0, 260.0), false, false, false, m);
        let (add_rect, add_icon) = compact.add.expect("compact add button");
        assert_eq!(compact.add_radii, Radii::new(0.0, 0.0, 0.0, r));
        assert_eq!(compact.disclosure_radii, Radii::new(0.0, 0.0, r, 0.0));
        let (add_painted, _) = quad_radii(&base_theme, move |ctx, t| {
            paint_layer_footer_button_radii(ctx, t, add_rect, add_icon, "layer-add-layer-symbolic", compact.add_radii, Interaction::HOVER);
        }).expect("compact add fill");
        assert_eq!(add_painted, Radii::new(0.0, 0.0, 0.0, r));
        let (disc_painted, _) = quad_radii(&base_theme, move |ctx, t| {
            paint_property_disclosure_button(ctx, t, compact.disclosure, compact.chevron, compact.disclosure_radii, false, Interaction::HOVER);
        }).expect("compact disclosure fill");
        assert_eq!(disc_painted, Radii::new(0.0, 0.0, r, 0.0));

        let squared = BubbleCardLayout::compute_with_summary_lines_in(
            Rect::new(0.0, 0.0, 320.0, 480.0), true, false, 0, Radii::new(26.0, 26.0, 0.0, 26.0), m,
        );
        assert_eq!(squared.disclosure_radii, Radii::new(0.0, 0.0, 0.0, 26.0));
    }
}
