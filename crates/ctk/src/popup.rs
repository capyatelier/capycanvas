use ctk_scene::{
    ClipTree, Color, DisplayList, DrawCmd, EffectId, EffectTree, HitRegionBuilder, Radii, Rect,
    SceneTransaction, ScrollTree, ShapeKind, Size, TextAlign, TextRun, TransformId, TransformTree,
};

use crate::palette::{PopupStyle, ResolvedColors};
use crate::placement::{Placement, PlacementRequest, normalize_anchor, place_anchored};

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
    pub hovered_item: Option<usize>,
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
            hovered_item: None,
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
            hovered_item: None,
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

    pub fn set_hover(&mut self, pos: [f32; 2]) -> bool {
        let next = self.hit_item(pos);
        if next != self.hovered_item {
            self.hovered_item = next;
            true
        } else {
            false
        }
    }
}

#[derive(Debug)]
pub struct PopupSceneProps<'a, M, A> {
    pub popup: &'a PopupModel<M, A>,
    pub colors: &'a ResolvedColors,
    pub style: &'a PopupStyle,
    pub scale: f32,
}

impl<M, A> PopupSceneProps<'_, M, A> {
    pub fn paint(&self) -> SceneTransaction {
        let popup = self.popup;
        let colors = self.colors;
        let style = self.style;
        let w = popup.logical_size[0].max(1) as f32;
        let h = popup.logical_size[1].max(1) as f32;
        let scale = self.scale.max(0.5);
        let mut transforms = TransformTree::new();
        let clips = ClipTree::new();
        let mut effects = EffectTree::new();
        let scrolls = ScrollTree::new();
        let mut list = DisplayList::new(Size::new(w, h), scale);

        let bg_rect = Rect::new(0.0, 0.0, w, h);
        let bg_fill = if colors.dark {
            [0.14, 0.15, 0.17, 0.96]
        } else {
            [0.97, 0.97, 0.98, 0.97]
        };

        match &popup.kind {
            PopupKind::Menu { .. } => {
                list.push(DrawCmd::QuadSdf {
                    rect: bg_rect,
                    radii: Radii::uniform(style.menu_radius),
                    shape: ShapeKind::Squircle,
                    fill: bg_fill,
                    border_color: colors.border,
                    border_width: style.border_width,
                    transform: TransformId::ROOT,
                    clip: None,
                    effect: EffectId::ROOT,
                });

                for &sep_y in &popup.separator_ys {
                    list.push(DrawCmd::QuadSdf {
                        rect: Rect::new(
                            style.pad_x + 4.0,
                            sep_y - 0.5,
                            (w - style.pad_x * 2.0 - 8.0).max(8.0),
                            1.0,
                        ),
                        radii: Radii::uniform(0.5),
                        shape: ShapeKind::Squircle,
                        fill: colors.border,
                        border_color: [0.0, 0.0, 0.0, 0.0],
                        border_width: 0.0,
                        transform: TransformId::ROOT,
                        clip: None,
                        effect: EffectId::ROOT,
                    });
                }

                for item in &popup.items {
                    let hovered = popup.hovered_item == Some(item.index) && item.enabled;
                    if hovered {
                        list.push(DrawCmd::QuadSdf {
                            rect: item.rect,
                            radii: Radii::uniform(style.item_radius),
                            shape: ShapeKind::Squircle,
                            fill: colors.selection_glass,
                            border_color: [0.0, 0.0, 0.0, 0.0],
                            border_width: 0.0,
                            transform: TransformId::ROOT,
                            clip: None,
                            effect: EffectId::ROOT,
                        });
                    }

                    let text_color = if item.enabled {
                        colors.text
                    } else {
                        Color(colors.secondary_text).with_alpha(0.45).to_array()
                    };

                    let mut label_x = item.rect.x + 10.0;
                    if item.selected == Some(true) {
                        let check_r = Rect::new(
                            item.rect.x + 6.0,
                            item.rect.y + (item.rect.height - style.icon_size) * 0.5,
                            style.icon_size,
                            style.icon_size,
                        );
                        list.push(DrawCmd::Icon {
                            rect: check_r,
                            name: "object-select-symbolic",
                            tint: colors.accent,
                            transform: TransformId::ROOT,
                            clip: None,
                            effect: EffectId::ROOT,
                        });
                        label_x = check_r.max_x() + 4.0;
                    }

                    let right_reserve = if item.has_submenu {
                        20.0
                    } else if let Some(sc) = &item.shortcut {
                        (sc.chars().count() as f32 * style.shortcut_char_width + 14.0)
                            .min(item.rect.width * 0.42)
                    } else {
                        8.0
                    };
                    let label_w = (item.rect.max_x() - right_reserve - label_x).max(16.0);
                    list.push(DrawCmd::TextRun(
                        TextRun::new(
                            item.label.as_str(),
                            Rect::new(
                                label_x,
                                item.rect.y + (item.rect.height - 15.0) * 0.5,
                                label_w,
                                15.0,
                            ),
                            style.font_size,
                            text_color,
                            TransformId::ROOT,
                            None,
                            EffectId::ROOT,
                        )
                        .with_max_lines(Some(1)),
                    ));

                    if item.has_submenu {
                        let arrow_r = Rect::new(
                            item.rect.max_x() - 18.0,
                            item.rect.y + (item.rect.height - style.icon_size) * 0.5,
                            style.icon_size,
                            style.icon_size,
                        );
                        list.push(DrawCmd::Icon {
                            rect: arrow_r,
                            name: "go-next-symbolic",
                            tint: colors.secondary_text,
                            transform: TransformId::ROOT,
                            clip: None,
                            effect: EffectId::ROOT,
                        });
                    } else if let Some(sc) = &item.shortcut {
                        let sc_w = (right_reserve - 8.0).max(12.0);
                        list.push(DrawCmd::TextRun(
                            TextRun::new(
                                sc.as_str(),
                                Rect::new(
                                    item.rect.max_x() - sc_w - 8.0,
                                    item.rect.y + (item.rect.height - 14.0) * 0.5,
                                    sc_w,
                                    14.0,
                                ),
                                style.shortcut_font_size,
                                colors.secondary_text,
                                TransformId::ROOT,
                                None,
                                EffectId::ROOT,
                            )
                            .with_align(TextAlign::End)
                            .with_max_lines(Some(1)),
                        ));
                    }
                }
            }
            PopupKind::Tooltip { text } => {
                list.push(DrawCmd::QuadSdf {
                    rect: bg_rect,
                    radii: Radii::uniform(style.tooltip_radius),
                    shape: ShapeKind::Squircle,
                    fill: bg_fill,
                    border_color: colors.border,
                    border_width: style.border_width,
                    transform: TransformId::ROOT,
                    clip: None,
                    effect: EffectId::ROOT,
                });
                list.push(DrawCmd::TextRun(
                    TextRun::new(
                        text.as_str(),
                        Rect::new(
                            style.tooltip_pad_x,
                            (h - 15.0) * 0.5,
                            (w - style.tooltip_pad_x * 2.0).max(8.0),
                            15.0,
                        ),
                        style.tooltip_font_size,
                        colors.text,
                        TransformId::ROOT,
                        None,
                        EffectId::ROOT,
                    )
                    .with_align(TextAlign::Center)
                    .with_max_lines(Some(1)),
                ));
            }
        }

        transforms.resolve();
        effects.resolve();
        let mut hit_builder = HitRegionBuilder::new();
        hit_builder.push(bg_rect, true, None);
        let hit_regions = hit_builder.build();

        SceneTransaction {
            display_list: list,
            transforms,
            clips,
            effects,
            scrolls,
            hit_regions,
            dirty_rects: Vec::new(),
            full_redraw: true,
        }
    }
}
