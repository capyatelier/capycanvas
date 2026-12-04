use std::sync::Arc;

use ctk_scene::{
    ClipTree, Color, DisplayList, EffectId, EffectTree, HitRegionBuilder, Radii, Rect,
    SceneTransaction, ScrollTree, Size, TextAlign, TransformId, TransformTree,
};

use crate::interaction::Interaction;
use crate::placement::{Placement, PlacementRequest, normalize_anchor, place_anchored};
use crate::sliders::TEXT_WEIGHT;
use crate::style::{ColorTokens, PopupStyle, StateStyle};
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
        ctx.declare(check_r).icon("object-select-symbolic", colors.accent, None).finish();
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
        ctx.declare(arrow_r).icon("go-next-symbolic", colors.secondary_text, None).finish();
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
