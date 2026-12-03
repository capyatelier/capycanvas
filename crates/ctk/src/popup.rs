use std::hash::Hash;
use std::sync::Arc;

use accesskit::{Action, Node, NodeId, Role};
use ctk_scene::{
    ClipTree, Color, DisplayList, DrawCmd, EffectId, EffectTree, HitRegionBuilder, Radii, Rect,
    SceneTransaction, ScrollTree, ShapeKind, Size, TextAlign, TextRun, TransformId, TransformTree,
};

use crate::a11y::{
    FocusPriority, TreeBuilder, action_button, ak_rect, labeled_button, set_click_enabled,
    text_run_node, toggled,
};
use crate::dispatch::EventResponse;
use crate::interaction::Interaction;
use crate::placement::{Placement, PlacementRequest, normalize_anchor, place_anchored};
use crate::retained::SubtreeBuilder;
use crate::sliders::TEXT_WEIGHT;
use crate::style::{ColorTokens, IconRole, PopupStyle, StateStyle, Tokens};
use crate::tree::{PaintCtx, Widget, paint_widget};

#[derive(Clone, Debug)]
pub enum PopupKind<M> {
    Menu { menu: M, title: String },
    Tooltip { text: String },
}

#[derive(Clone, Debug)]
pub struct PopupItemSpec<A> {
    pub label: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub selected: Option<bool>,
    pub has_submenu: bool,
    pub action: Option<A>,
}

#[derive(Clone, Debug)]
pub struct PopupItemLayout<A> {
    pub index: usize,
    pub rect: Rect,
    pub label: String,
    shortcut: Option<String>,
    pub enabled: bool,
    pub selected: Option<bool>,
    pub has_submenu: bool,
    pub action: Option<A>,
}

#[derive(Clone, Debug)]
pub struct PopupModel<M, A> {
    pub id: u64,
    pub kind: PopupKind<M>,
    pub anchor_rect: Rect,
    pub logical_size: [u32; 2],
    pub grab: bool,
    pub items: Vec<PopupItemLayout<A>>,
    separator_ys: Vec<f32>,
    pub opened_input_ns: u64,
}

impl<M, A> PopupModel<M, A> {
    pub fn from_sections(
        id: u64,
        menu: M,
        title: String,
        sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect,
        style: &PopupStyle,
        opened_input_ns: u64,
    ) -> Self {
        let mut flat: Vec<Vec<PopupItemSpec<A>>> = Vec::new();
        for section in sections {
            let visible: Vec<PopupItemSpec<A>> = section
                .into_iter()
                .filter(|item| !item.label.is_empty())
                .collect();
            if !visible.is_empty() {
                flat.push(visible);
            }
        }
        let mut max_text_w = style.min_width - style.pad_x * 2.0;
        for section in &flat {
            for item in section {
                let shortcut_chars = item
                    .shortcut
                    .as_ref()
                    .map_or(0, |s| s.chars().count() + 3);
                let est = (item.label.chars().count() + shortcut_chars) as f32 * style.char_width
                    + 44.0;
                max_text_w = max_text_w.max(est);
            }
        }
        let width = (max_text_w + style.pad_x * 2.0).clamp(style.min_width, style.max_width);
        let row_w = (width - style.pad_x * 2.0).max(32.0);
        let mut y = style.pad_y;
        let mut items = Vec::new();
        let mut separator_ys = Vec::new();
        for (s_idx, section) in flat.into_iter().enumerate() {
            if s_idx > 0 {
                separator_ys.push(y + style.separator_height * 0.5);
                y += style.separator_height;
            }
            for item in section {
                let index = items.len();
                items.push(PopupItemLayout {
                    index,
                    rect: Rect::new(style.pad_x, y, row_w, style.row_height),
                    label: item.label,
                    shortcut: item.shortcut,
                    enabled: item.enabled,
                    selected: item.selected,
                    has_submenu: item.has_submenu,
                    action: item.action,
                });
                y += style.row_height;
            }
        }
        let height = (y + style.pad_y).max(style.row_height + style.pad_y * 2.0);
        Self {
            id,
            kind: PopupKind::Menu { menu, title },
            anchor_rect: normalize_anchor(anchor_rect),
            logical_size: [width.ceil() as u32, height.ceil() as u32],
            grab: true,
            items,
            separator_ys,
            opened_input_ns,
        }
    }

    pub fn tooltip(
        id: u64,
        text: String,
        anchor_rect: Rect,
        style: &PopupStyle,
        opened_input_ns: u64,
    ) -> Self {
        let est_w = (text.chars().count() as f32 * style.tooltip_char_width
            + style.tooltip_pad_x * 2.0)
            .clamp(style.tooltip_min_width, style.tooltip_max_width);
        let est_h = (15.0 + style.tooltip_pad_y * 2.0).max(style.tooltip_min_height);
        Self {
            id,
            kind: PopupKind::Tooltip { text },
            anchor_rect: normalize_anchor(anchor_rect),
            logical_size: [est_w.ceil() as u32, est_h.ceil() as u32],
            grab: false,
            items: Vec::new(),
            separator_ys: Vec::new(),
            opened_input_ns,
        }
    }

    pub(crate) fn placement(&self, viewport: Rect) -> Placement {
        let size = Size::new(
            self.logical_size[0].max(1) as f32,
            self.logical_size[1].max(1) as f32,
        );
        place_anchored(PlacementRequest::new(self.anchor_rect, size, viewport))
    }

    pub fn placed_rect(&self, viewport: Rect) -> Rect {
        self.placement(viewport).rect
    }

    pub fn hit_item(&self, pos: [f32; 2]) -> Option<usize> {
        self.items
            .iter()
            .find(|item| item.rect.contains(pos))
            .map(|item| item.index)
    }
}

pub struct PopupView<'a, M, A> {
    pub popup: &'a PopupModel<M, A>,
    pub hovered_item: Option<usize>,
    pub colors: &'a ColorTokens,
    pub style: &'a PopupStyle,
    pub scale: f32,
}

impl<M, A> PopupView<'_, M, A> {
    pub fn scene(&mut self) -> SceneTransaction {
        let w = self.popup.logical_size[0].max(1) as f32;
        let h = self.popup.logical_size[1].max(1) as f32;
        let mut transforms = TransformTree::new();
        let mut clips = ClipTree::new();
        let mut effects = EffectTree::new();
        let mut list = DisplayList::new(Size::new(w, h), self.scale.max(0.5));
        paint_widget(self, &mut list, &mut clips, TransformId::ROOT, None, EffectId::ROOT);
        transforms.resolve();
        effects.resolve();
        let mut hits = HitRegionBuilder::new();
        hits.push(Rect::new(0.0, 0.0, w, h), true, None);
        SceneTransaction {
            display_list: Arc::new(list),
            transforms,
            clips,
            effects,
            scrolls: ScrollTree::new(),
            hit_regions: hits.build(),
            dirty_rects: Vec::new(),
            full_redraw: true,
        }
    }
}

impl<M, A> Widget for PopupView<'_, M, A> {
    fn paint(&mut self, ctx: &mut PaintCtx<'_>) {
        let (popup, colors, style) = (self.popup, self.colors, self.style);
        let w = popup.logical_size[0].max(1) as f32;
        let h = popup.logical_size[1].max(1) as f32;
        let bg_rect = Rect::new(0.0, 0.0, w, h);
        let bg_fill = Color(if colors.dark {
            [0.14, 0.15, 0.17, 0.96]
        } else {
            [0.97, 0.97, 0.98, 0.97]
        });
        let radius = match popup.kind {
            PopupKind::Menu { .. } => style.menu_radius,
            PopupKind::Tooltip { .. } => style.tooltip_radius,
        };
        ctx.declare(bg_rect)
            .radii(Radii::uniform(radius))
            .fill(bg_fill)
            .border(colors.border, style.border_width)
            .finish();
        match &popup.kind {
            PopupKind::Menu { .. } => {
                for &sep_y in &popup.separator_ys {
                    let sep_w = (w - style.pad_x * 2.0 - 8.0).max(8.0);
                    let sep = Rect::new(style.pad_x + 4.0, sep_y - 0.5, sep_w, 1.0);
                    ctx.declare(sep).radii(Radii::uniform(0.5)).fill(colors.border).finish();
                }
                let row_fill = StateStyle {
                    base: Color([0.0; 4]),
                    hover: Some(colors.selection),
                    disabled: Some(Color([0.0; 4])),
                    ..StateStyle::uniform(Color([0.0; 4]))
                };
                for item in &popup.items {
                    let state = Interaction::NONE
                        .with(Interaction::HOVER, self.hovered_item == Some(item.index))
                        .with(Interaction::DISABLED, !item.enabled);
                    paint_menu_item(ctx, item, state, &row_fill, colors, style);
                }
            }
            PopupKind::Tooltip { text } => {
                let text_w = (w - style.tooltip_pad_x * 2.0).max(8.0);
                let text_rect = Rect::new(style.tooltip_pad_x, (h - 15.0) * 0.5, text_w, 15.0);
                let font = style.tooltip_font_size;
                ctx.declare(text_rect)
                    .text(text.as_str(), font, TEXT_WEIGHT, colors.text, TextAlign::Center)
                    .max_lines(Some(1))
                    .finish();
            }
        }
    }
}

fn paint_menu_item<A>(
    ctx: &mut PaintCtx<'_>,
    item: &PopupItemLayout<A>,
    interaction: Interaction,
    row_fill: &StateStyle<Color>,
    colors: &ColorTokens,
    style: &PopupStyle,
) {
    let fill = *row_fill.resolve(interaction);
    if fill.0[3] > 0.0 {
        ctx.declare(item.rect)
            .radii(Radii::uniform(style.item_radius))
            .fill(fill)
            .finish();
    }
    let text_color = if item.enabled {
        colors.text
    } else {
        colors.secondary_text.with_alpha(0.45)
    };
    let mut label_x = item.rect.x + 10.0;
    if item.selected == Some(true) {
        let check_r = Rect::new(
            item.rect.x + 6.0,
            item.rect.y + (item.rect.height - style.icon_size) * 0.5,
            style.icon_size,
            style.icon_size,
        );
        ctx.declare(check_r).icon(style.check_icon, colors.accent, None).finish();
        label_x = check_r.max_x() + 4.0;
    }
    let right_reserve = if item.has_submenu {
        20.0
    } else if let Some(sc) = &item.shortcut {
        (sc.chars().count() as f32 * style.shortcut_char_width + 14.0).min(item.rect.width * 0.42)
    } else {
        8.0
    };
    let label_w = (item.rect.max_x() - right_reserve - label_x).max(16.0);
    ctx.declare(Rect::new(label_x, item.rect.y + (item.rect.height - 15.0) * 0.5, label_w, 15.0))
        .text(item.label.as_str(), style.font_size, TEXT_WEIGHT, text_color, TextAlign::Start)
        .max_lines(Some(1))
        .finish();
    if item.has_submenu {
        let arrow_r = Rect::new(
            item.rect.max_x() - 18.0,
            item.rect.y + (item.rect.height - style.icon_size) * 0.5,
            style.icon_size,
            style.icon_size,
        );
        ctx.declare(arrow_r).icon(style.submenu_icon, colors.secondary_text, None).finish();
    } else if let Some(sc) = &item.shortcut {
        let sc_w = (right_reserve - 8.0).max(12.0);
        let sc_y = item.rect.y + (item.rect.height - 14.0) * 0.5;
        let sc_color = colors.secondary_text;
        ctx.declare(Rect::new(item.rect.max_x() - sc_w - 8.0, sc_y, sc_w, 14.0))
            .text(sc.as_str(), style.shortcut_font_size, TEXT_WEIGHT, sc_color, TextAlign::End)
            .max_lines(Some(1))
            .finish();
    }
}

#[derive(Clone, Debug)]
pub struct PopupStack<M, A> {
    menu: Option<PopupModel<M, A>>,
    tooltip: Option<PopupModel<M, A>>,
    next_id: u64,
}

impl<M, A> Default for PopupStack<M, A> {
    fn default() -> Self {
        Self { menu: None, tooltip: None, next_id: 1 }
    }
}

impl<M, A> PopupStack<M, A> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn menu(&self) -> Option<&PopupModel<M, A>> {
        self.menu.as_ref()
    }

    pub fn tooltip(&self) -> Option<&PopupModel<M, A>> {
        self.tooltip.as_ref()
    }

    pub fn open_menu_key(&self) -> Option<&M> {
        match self.menu.as_ref().map(|p| &p.kind) {
            Some(PopupKind::Menu { menu, .. }) => Some(menu),
            _ => None,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn open_menu(
        &mut self, menu: M, title: String, sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect, style: &PopupStyle, input_ns: u64,
    ) -> &PopupModel<M, A> {
        let id = self.alloc_id();
        self.tooltip = None;
        self.menu.insert(PopupModel::from_sections(id, menu, title, sections, anchor_rect, style, input_ns))
    }

    pub fn open_tooltip(&mut self, text: String, anchor_rect: Rect, style: &PopupStyle, input_ns: u64) -> bool {
        if self.menu.is_some()
            || self.tooltip.as_ref().is_some_and(|e| {
                matches!(&e.kind, PopupKind::Tooltip { text: t } if t == &text)
                    && (e.anchor_rect.x - anchor_rect.x).abs() < 1.0
                    && (e.anchor_rect.y - anchor_rect.y).abs() < 1.0
            })
        {
            return false;
        }
        let id = self.alloc_id();
        self.tooltip = Some(PopupModel::tooltip(id, text, anchor_rect, style, input_ns));
        true
    }

    pub fn close_menu(&mut self) -> bool { self.menu.take().is_some() }
    pub fn close_tooltip(&mut self) -> bool { self.tooltip.take().is_some() }
    pub fn dismiss_top(&mut self) -> (bool, bool) {
        if self.menu.take().is_some() { (true, true) } else { (self.tooltip.take().is_some(), false) }
    }
    pub fn dismiss_all(&mut self) -> (bool, bool) { (self.menu.take().is_some(), self.tooltip.take().is_some()) }
    pub fn hit_menu_item(&self, pos: [f32; 2]) -> Option<usize> { self.menu.as_ref().and_then(|p| p.hit_item(pos)) }

    pub fn activate_menu_item<Msg>(&mut self, index: usize, make_msg: impl FnOnce(A) -> Msg) -> EventResponse<Msg> where A: Clone {
        let mut resp = EventResponse::default();
        if let Some(action) = self.menu.as_ref().and_then(|p| p.items.get(index)).filter(|i| i.enabled).map(|i| i.action.clone()) {
            if let Some(action) = action { resp.messages.push(make_msg(action)); }
            self.menu = None;
            resp.popup_changed = true;
            resp.a11y_changed = true;
            resp.needs_rebuild = true;
            resp.consumed = true;
        }
        resp
    }

    pub fn scene(popup: &PopupModel<M, A>, hovered_item: Option<usize>, colors: &ColorTokens, style: &PopupStyle, scale: f32) -> SceneTransaction {
        let hovered = matches!(popup.kind, PopupKind::Menu { .. }).then_some(hovered_item).flatten();
        PopupView { popup, hovered_item: hovered, colors, style, scale }.scene()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PopupA11yIds {
    pub root: NodeId,
    pub menu: NodeId,
    pub item_base: u64,
    pub tooltip: NodeId,
}

impl PopupA11yIds {
    pub fn item_index(self, node: NodeId) -> Option<usize> {
        (self.item_base..self.item_base + 512).contains(&node.0).then(|| (node.0 - self.item_base) as usize)
    }

    pub fn emit<M, A, K: Copy + Eq + Hash>(
        self, stack: &PopupStack<M, A>, viewport: [f32; 2],
        item_author_id: impl Fn(&PopupItemLayout<A>) -> String, tree: &mut TreeBuilder<K>,
    ) {
        let vp_rect = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
        if let Some(popup) = stack.menu() {
            let mut item_ids = Vec::with_capacity(popup.items.len());
            for item in &popup.items {
                let iid = NodeId(self.item_base + item.index as u64);
                let mut node = Node::new(Role::MenuItem);
                node.set_author_id(item_author_id(item));
                node.set_label(item.label.as_str());
                node.set_bounds(ak_rect(item.rect));
                set_click_enabled(&mut node, item.enabled);
                if let Some(sel) = item.selected { node.set_toggled(toggled(sel)); }
                if tree.push_node(iid, node) { item_ids.push(iid); }
            }
            let title = match &popup.kind {
                PopupKind::Menu { title, .. } => title.as_str(),
                PopupKind::Tooltip { .. } => "Menu",
            };
            let mut menu = Node::new(Role::Menu);
            menu.set_label(title);
            menu.set_bounds(ak_rect(popup.placed_rect(vp_rect)));
            menu.set_expanded(true);
            menu.set_children(item_ids);
            tree.push_child(self.root, self.menu, menu);
            tree.request_focus(FocusPriority::POPUP, self.menu);
        }
        if let Some(tip) = stack.tooltip() && let PopupKind::Tooltip { text } = &tip.kind {
            let mut tooltip = Node::new(Role::Tooltip);
            tooltip.set_label(text.as_str());
            tooltip.set_bounds(ak_rect(tip.placed_rect(vp_rect)));
            tree.push_child(self.root, self.tooltip, tooltip);
        }
    }
}

pub struct ModalDialogButton<'a, T> {
    pub label: &'a str,
    pub fill: [f32; 4],
    pub text_color: [f32; 4],
    pub target: T,
    pub a11y_id: NodeId,
}

pub struct ModalDialogProps<'a, T, O> {
    pub viewport: [f32; 2],
    pub card_w: f32,
    pub heading: &'a str,
    pub description: &'a str,
    pub backdrop: T,
    pub buttons: &'a [ModalDialogButton<'a, T>],
    pub btn_gap: f32,
    pub root_id: NodeId,
    pub dialog_id: NodeId,
    pub focus_id: NodeId,
    pub owner: O,
}

pub fn paint_modal_dialog<T: Clone, O: Copy>(props: ModalDialogProps<'_, T, O>, colors: &ColorTokens, out: &mut SubtreeBuilder<T, O>) {
    let vp_rect = Rect::new(0.0, 0.0, props.viewport[0], props.viewport[1]);
    out.push_quad(vp_rect, Radii::ZERO, ShapeKind::Squircle, colors.scrim.0, [0.0; 4], 0.0, TransformId::ROOT, None, EffectId::ROOT);
    out.hits.push(vp_rect, true, None, props.backdrop);

    let card_w = props.card_w.min((props.viewport[0] - 32.0).max(260.0));
    let card_h = 172.0_f32;
    let card = Rect::new(((props.viewport[0] - card_w) * 0.5).round(), ((props.viewport[1] - card_h) * 0.5).round(), card_w, card_h);
    out.push_quad(card, Radii::uniform(16.0), ShapeKind::Squircle, colors.surface.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
    out.push_text(props.heading, Rect::new(card.x + 20.0, card.y + 20.0, card.width - 40.0, 24.0), 15.0, colors.text.0, 600.0, TextAlign::Start, TransformId::ROOT, None, EffectId::ROOT);
    out.list.push(DrawCmd::TextRun(
        TextRun::new(props.description, Rect::new(card.x + 20.0, card.y + 52.0, card.width - 40.0, 48.0), 12.5, colors.secondary_text.0, TransformId::ROOT, None, EffectId::ROOT)
            .with_max_lines(Some(3)),
    ));
    let count = props.buttons.len().max(1) as f32;
    let (btn_h, btn_w) = (34.0, (card.width - 40.0 - props.btn_gap * (count - 1.0)) / count);
    let btn_y = card.max_y() - btn_h - 18.0;
    let declare = out.declares_a11y();
    let mut dialog_children = if declare { Vec::with_capacity(props.buttons.len()) } else { Vec::new() };
    for (idx, btn) in props.buttons.iter().enumerate() {
        let r = Rect::new(card.x + 20.0 + idx as f32 * (btn_w + props.btn_gap), btn_y, btn_w, btn_h);
        out.push_quad(r, Radii::uniform(10.0), ShapeKind::Squircle, btn.fill, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
        out.push_text(btn.label, Rect::new(r.x + 8.0, r.y + (r.height - 16.0) * 0.5, r.width - 16.0, 16.0), 13.0, btn.text_color, 500.0, TextAlign::Center, TransformId::ROOT, None, EffectId::ROOT);
        out.hits.push(r, true, None, btn.target.clone());
        if declare {
            out.push_a11y_owned(None, btn.a11y_id, || action_button(btn.label, r), props.owner);
            dialog_children.push(btn.a11y_id);
        }
    }
    if !dialog_children.is_empty() {
        out.push_a11y_owned(
            Some(props.root_id),
            props.dialog_id,
            || {
                let mut dialog = Node::new(Role::AlertDialog);
                dialog.set_label(props.heading);
                dialog.set_description(props.description);
                dialog.set_bounds(ak_rect(vp_rect));
                dialog.set_children(dialog_children);
                dialog
            },
            props.owner,
        );
        out.request_a11y_focus(FocusPriority::MODAL, props.focus_id);
    }
}

pub fn toast_banner_rect(viewport: [f32; 2]) -> Rect {
    let (w, h) = ((viewport[0] - 48.0).clamp(220.0, 520.0), 36.0);
    Rect::new(((viewport[0] - w) * 0.5).round(), (viewport[1] - h - 18.0).max(8.0).round(), w, h)
}

pub fn paint_toast_banner<T, O>(
    banner: Rect, message: &str, is_error: bool, colors: &ColorTokens, out: &mut SubtreeBuilder<T, O>,
) {
    out.content_damage_base.push(banner);
    let border = if is_error { colors.error.0 } else { colors.border.0 };
    let text = if is_error { colors.error.0 } else { colors.text.0 };
    out.push_quad(banner, Radii::uniform(12.0), ShapeKind::Squircle, colors.surface.0, border, 1.0, TransformId::ROOT, None, EffectId::ROOT);
    out.push_text(message, Rect::new(banner.x + 14.0, banner.y + 10.0, banner.width - 28.0, 16.0), 12.5, text, 400.0, TextAlign::Center, TransformId::ROOT, None, EffectId::ROOT);
}

pub struct ActionBarItem<T> {
    pub author_id: String,
    pub label: String,
    pub display: String,
    pub target: T,
    pub enabled: bool,
    pub accent: bool,
    pub checkable: bool,
    pub selected: bool,
}

#[allow(clippy::too_many_arguments)]
pub fn paint_action_bar<T, O: Copy>(
    items: Vec<ActionBarItem<T>>, viewport: [f32; 2], colors: &ColorTokens,
    parent_id: NodeId, bar_id: NodeId, item_base: u64, bar_author_id: &str, bar_label: &str,
    owner: O, out: &mut SubtreeBuilder<T, O>,
) -> Option<Rect> {
    if items.is_empty() { return None; }
    let (gap, pad, btn_h) = (6.0_f32, 6.0_f32, 32.0_f32);
    let widths: Vec<f32> = items.iter().map(|b| (b.display.chars().count() as f32 * 7.2 + 20.0).clamp(36.0, 148.0)).collect();
    let raw_sum = widths.iter().sum::<f32>().max(1.0);
    let gap_sum = gap * widths.len().saturating_sub(1) as f32;
    let total_w = (raw_sum + gap_sum + pad * 2.0).min((viewport[0] - 24.0).max(120.0));
    let bar_h = btn_h + pad * 2.0;
    let bar_rect = Rect::new(((viewport[0] - total_w) * 0.5).round(), (viewport[1] - bar_h - 60.0).max(52.0).round(), total_w, bar_h);
    out.push_quad(bar_rect, Radii::uniform(14.0), ShapeKind::Squircle, colors.surface.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
    let scale = ((bar_rect.width - pad * 2.0 - gap_sum).max(32.0) / raw_sum).min(1.0);
    let declare = out.declares_a11y();
    let mut bar_children = if declare { Vec::with_capacity(items.len()) } else { Vec::new() };
    let mut bar_a11y_bounds = Rect::ZERO;
    let mut x = bar_rect.x + pad;
    for (idx, (btn, raw_w)) in items.into_iter().zip(widths).enumerate() {
        let w = (raw_w * scale).max(24.0);
        let r = Rect::new(x, bar_rect.y + pad, w, btn_h);
        let fill = if btn.accent || btn.selected { colors.accent.0 } else { colors.control_fill.0 };
        let fg = if btn.accent || btn.selected { colors.accent_fg.0 } else if btn.enabled { colors.text.0 } else { colors.secondary_text.0 };
        out.push_quad(r, Radii::uniform(8.0), ShapeKind::Squircle, fill, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
        out.push_text(btn.display.as_str(), Rect::new(r.x + 6.0, r.y + (r.height - 16.0) * 0.5, (r.width - 12.0).max(8.0), 16.0), 12.5, fg, 400.0, TextAlign::Center, TransformId::ROOT, None, EffectId::ROOT);
        out.hits.push(r, true, None, btn.target);
        if declare {
            let bid = NodeId(item_base + idx as u64);
            out.push_a11y_owned(None, bid, || {
                let mut node = Node::new(Role::Button);
                node.set_author_id(btn.author_id);
                node.set_label(btn.label);
                node.set_bounds(ak_rect(r));
                if btn.checkable { node.set_toggled(toggled(btn.selected)); }
                set_click_enabled(&mut node, btn.enabled);
                node
            }, owner);
            bar_children.push(bid);
            bar_a11y_bounds = if bar_a11y_bounds.is_empty() { r } else { bar_a11y_bounds.union(r) };
        }
        x += w + gap;
    }
    if !bar_children.is_empty() {
        out.push_a11y_owned(Some(parent_id), bar_id, || {
            let mut bar = Node::new(Role::Toolbar);
            bar.set_author_id(bar_author_id);
            bar.set_label(bar_label);
            bar.set_bounds(ak_rect(bar_a11y_bounds));
            bar.set_children(bar_children);
            bar
        }, owner);
    }
    Some(bar_rect)
}

pub struct SearchDialogIds<'a> {
    pub parent: NodeId,
    pub dialog: NodeId,
    pub input: NodeId,
    pub run: NodeId,
    pub close: NodeId,
    pub results: NodeId,
    pub result_base: u64,
    pub dialog_author: &'a str,
    pub input_author: &'a str,
    pub close_author: &'a str,
    pub results_author: &'a str,
    pub result_prefix: &'a str,
}

pub struct SearchDialogProps<'a, T> {
    pub viewport: [f32; 2],
    pub card_w: f32,
    pub card_y: f32,
    pub radius: f32,
    pub inset: f32,
    pub gap: f32,
    pub row_h: f32,
    pub query: &'a str,
    pub dialog_title: &'a str,
    pub input_label: &'a str,
    pub close_label: &'a str,
    pub results_label: &'a str,
    pub selected: usize,
    pub show_results: bool,
    pub result_count: usize,
    pub backdrop: T,
    pub input_hit: T,
    pub close_hit: T,
    pub ids: SearchDialogIds<'a>,
}

pub fn paint_search_dialog<T, O, S: AsRef<str>>(
    props: SearchDialogProps<'_, T>, tokens: &Tokens, out: &mut SubtreeBuilder<T, O>,
    mut result_item: impl FnMut(usize) -> (S, bool, T),
) {
    let colors = &tokens.color;
    out.hits.push(Rect::new(0.0, 0.0, props.viewport[0], props.viewport[1]), true, None, props.backdrop);
    let row_gap = 2.0_f32;
    let card_w = props.card_w.max(240.0).min((props.viewport[0] - 16.0).max(240.0));
    let (card_x, card_y) = (((props.viewport[0] - card_w) * 0.5).max(8.0).round(), props.card_y.max(16.0).round());
    let max_rows = (((props.viewport[1] - card_y - 104.0) / (props.row_h + row_gap)).floor() as usize).clamp(1, 10);
    let visible_rows = if props.show_results { props.result_count.min(max_rows) } else { 0 };
    let rows_h = if visible_rows > 0 { props.gap + visible_rows as f32 * props.row_h + visible_rows.saturating_sub(1) as f32 * row_gap } else { 0.0 };
    let card = Rect::new(card_x, card_y, card_w, (props.inset * 2.0 + 32.0 + rows_h + 24.0).min((props.viewport[1] - card_y - 8.0).max(96.0)));
    out.push_quad(card, Radii::uniform(props.radius), ShapeKind::Squircle, colors.surface.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);

    let close_sz = 32.0_f32;
    let input_rect = Rect::new(card.x + props.inset, card.y + props.inset, (card.width - props.inset * 2.0 - close_sz - props.gap).max(80.0), 32.0);
    let close_rect = Rect::new(card.max_x() - props.inset - close_sz, card.y + props.inset, close_sz, close_sz);
    out.push_quad(input_rect, Radii::uniform(8.0), ShapeKind::Squircle, colors.control_fill.0, colors.accent.0, 1.5, TransformId::ROOT, None, EffectId::ROOT);
    out.push_text(props.query, Rect::new(input_rect.x + 10.0, input_rect.y + 7.0, (input_rect.width - 20.0).max(8.0), 18.0), 13.0, colors.text.0, 400.0, TextAlign::Start, TransformId::ROOT, None, EffectId::ROOT);
    out.hits.push(input_rect, true, None, props.input_hit);

    let declare = out.declares_a11y();
    let ids = &props.ids;
    if declare {
        out.push_a11y(None, ids.run, || text_run_node(props.query.to_owned(), input_rect));
        out.push_a11y(None, ids.input, || {
            let mut n = Node::new(Role::SearchInput);
            n.set_author_id(ids.input_author);
            n.set_label(props.input_label);
            n.set_value(props.query);
            n.set_bounds(ak_rect(input_rect));
            n.set_children(vec![ids.run]);
            n.add_action(Action::SetValue);
            n.add_action(Action::Focus);
            n
        });
    }

    out.push_quad(close_rect, Radii::uniform(8.0), ShapeKind::Squircle, colors.control_fill.0, colors.border.0, 1.0, TransformId::ROOT, None, EffectId::ROOT);
    out.push_icon(Rect::new(close_rect.x + 8.0, close_rect.y + 8.0, 16.0, 16.0), tokens.icons.name(IconRole::WindowClose), colors.text.0, TransformId::ROOT, None, EffectId::ROOT);
    out.hits.push(close_rect, true, None, props.close_hit);
    if declare {
        out.push_a11y(None, ids.close, || labeled_button(ids.close_author, props.close_label, close_rect));
    }

    let mut bar_children = if declare { vec![ids.input, ids.close] } else { Vec::new() };
    let mut bar_bounds = input_rect.union(close_rect);
    if visible_rows > 0 {
        let mut ry = input_rect.max_y() + props.gap;
        let mut result_ids = if declare { Vec::with_capacity(visible_rows) } else { Vec::new() };
        let mut results_bounds = Rect::ZERO;
        for idx in 0..visible_rows {
            let (label, enabled, target) = result_item(idx);
            let row_rect = Rect::new(card.x + props.inset, ry, card.width - props.inset * 2.0, props.row_h);
            let is_sel = idx == props.selected;
            out.push_quad(row_rect, Radii::uniform(8.0), ShapeKind::Squircle, if is_sel { colors.selection.0 } else { [0.0; 4] }, if is_sel { colors.accent.0 } else { [0.0; 4] }, if is_sel { 1.0 } else { 0.0 }, TransformId::ROOT, None, EffectId::ROOT);
            let fg = if enabled { colors.text.0 } else { colors.secondary_text.0 };
            out.push_text(label.as_ref(), Rect::new(row_rect.x + 12.0, row_rect.y + (row_rect.height - 18.0) * 0.5, (row_rect.width - 24.0).max(8.0), 18.0), 13.0, fg, 400.0, TextAlign::Start, TransformId::ROOT, None, EffectId::ROOT);
            out.hits.push(row_rect, true, None, target);
            if declare {
                let rid = NodeId(ids.result_base + idx as u64);
                out.push_a11y(None, rid, || {
                    let mut row = Node::new(Role::Button);
                    row.set_author_id(format!("{}{idx}", ids.result_prefix));
                    row.set_label(label.as_ref());
                    row.set_bounds(ak_rect(row_rect));
                    set_click_enabled(&mut row, enabled);
                    row
                });
                result_ids.push(rid);
                results_bounds = if results_bounds.is_empty() { row_rect } else { results_bounds.union(row_rect) };
            }
            ry += props.row_h + row_gap;
        }
        if !result_ids.is_empty() {
            out.push_a11y(None, ids.results, || {
                let mut list = Node::new(Role::Group);
                list.set_author_id(ids.results_author);
                list.set_label(props.results_label);
                list.set_bounds(ak_rect(results_bounds));
                list.set_children(result_ids);
                list
            });
            bar_children.push(ids.results);
            bar_bounds = bar_bounds.union(results_bounds);
        }
    }
    if declare {
        out.push_a11y(Some(ids.parent), ids.dialog, || {
            let mut bar = Node::new(Role::Dialog);
            bar.set_author_id(ids.dialog_author);
            bar.set_label(props.dialog_title);
            bar.set_bounds(ak_rect(bar_bounds));
            bar.set_children(bar_children);
            bar
        });
        out.request_a11y_focus(FocusPriority::SEARCH, ids.input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Tokens;

    #[test]
    fn popup_stack_opens_deduplicates_activates_and_emits_a11y() {
        let tokens = Tokens::dark();
        let style = PopupStyle::new(&tokens);
        let mut stack: PopupStack<&str, u32> = PopupStack::new();

        assert!(stack.open_tooltip("Tip".into(), Rect::new(10.0, 20.0, 30.0, 20.0), &style, 1));
        assert!(!stack.open_tooltip("Tip".into(), Rect::new(10.4, 20.2, 30.0, 20.0), &style, 2));
        assert!(stack.tooltip().is_some());

        let sections = vec![vec![
            PopupItemSpec { label: "Disabled".into(), shortcut: None, enabled: false, selected: None, has_submenu: false, action: Some(1) },
            PopupItemSpec { label: "Save".into(), shortcut: Some("Ctrl+S".into()), enabled: true, selected: Some(true), has_submenu: false, action: Some(2) },
        ]];
        stack.open_menu("file", "File".into(), sections, Rect::new(8.0, 40.0, 48.0, 24.0), &style, 3);
        assert!(stack.tooltip().is_none());
        assert_eq!(stack.open_menu_key(), Some(&"file"));
        assert!(!stack.open_tooltip("Blocked".into(), Rect::new(10.0, 20.0, 10.0, 10.0), &style, 4));

        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 100, tooltip: NodeId(3) };
        let mut tb = TreeBuilder::<u8>::new(NodeId(1), NodeId(1));
        ids.emit(&stack, [800.0, 600.0], |i| format!("item-{}", i.index), &mut tb);
        let built = tb.finish(Node::new(Role::Window));
        assert_eq!(built.update.focus, NodeId(2));
        assert_eq!(ids.item_index(NodeId(101)), Some(1));

        let disabled = stack.activate_menu_item(0, |a| a);
        assert!(!disabled.consumed);
        assert!(stack.menu().is_some());

        let activated = stack.activate_menu_item(1, |a| a);
        assert!(activated.consumed && activated.popup_changed);
        assert_eq!(activated.messages, vec![2]);
        assert!(stack.menu().is_none());
    }

    #[test]
    fn paint_modal_dialog_emits_scrim_hits_and_alert_dialog_a11y() {
        let tokens = Tokens::dark();
        let mut out: SubtreeBuilder<u32, u8> = SubtreeBuilder::new([800.0, 600.0], 1.0, true);
        let buttons = [
            ModalDialogButton { label: "Cancel", fill: tokens.color.control_fill.0, text_color: tokens.color.text.0, target: 1, a11y_id: NodeId(11) },
            ModalDialogButton { label: "Save", fill: tokens.color.accent.0, text_color: tokens.color.accent_fg.0, target: 2, a11y_id: NodeId(12) },
        ];
        paint_modal_dialog(
            ModalDialogProps {
                viewport: [800.0, 600.0],
                card_w: 400.0,
                heading: "Save?",
                description: "Unsaved changes",
                backdrop: 0,
                buttons: &buttons,
                btn_gap: 8.0,
                root_id: NodeId(1),
                dialog_id: NodeId(10),
                focus_id: NodeId(12),
                owner: 7,
            },
            &tokens.color,
            &mut out,
        );
        assert_eq!(out.hits.iter().count(), 3);
        let subtree = out.finish_owned(1, 7);
        assert!(subtree.has_declared_a11y());

        let mut bar_out: SubtreeBuilder<u32, u8> = SubtreeBuilder::new([800.0, 600.0], 1.0, true);
        let banner = toast_banner_rect([800.0, 600.0]);
        paint_toast_banner(banner, "Saved", false, &tokens.color, &mut bar_out);
        let bar_rect = paint_action_bar(
            vec![ActionBarItem { author_id: "a".into(), label: "Apply".into(), display: "Apply".into(), target: 10, enabled: true, accent: true, checkable: false, selected: false }],
            [800.0, 600.0], &tokens.color, NodeId(1), NodeId(20), 200, "bar", "Actions", 7, &mut bar_out,
        );
        assert!(bar_rect.is_some());
        assert_eq!(bar_out.hits.iter().count(), 1);

        let mut search_out: SubtreeBuilder<u32, u8> = SubtreeBuilder::new([800.0, 600.0], 1.0, true);
        paint_search_dialog(
            SearchDialogProps {
                viewport: [800.0, 600.0], card_w: 360.0, card_y: 48.0, radius: 12.0, inset: 12.0,
                gap: 8.0, row_h: 32.0, query: "zoom", dialog_title: "Search", input_label: "Query",
                close_label: "Close", results_label: "Results", selected: 0, show_results: true,
                result_count: 1, backdrop: 0, input_hit: 1, close_hit: 2,
                ids: SearchDialogIds {
                    parent: NodeId(1), dialog: NodeId(30), input: NodeId(31), run: NodeId(32),
                    close: NodeId(33), results: NodeId(34), result_base: 300,
                    dialog_author: "dlg", input_author: "inp", close_author: "cls",
                    results_author: "res", result_prefix: "row-",
                },
            },
            &tokens, &mut search_out, |_| ("Zoom In", true, 3),
        );
        assert_eq!(search_out.hits.iter().count(), 4);
        assert!(search_out.finish_owned(1, 7).has_declared_a11y());
    }
}
