use std::hash::Hash;

use accesskit::{Node, NodeId, Role};
use ctk_scene::{Rect, SceneTransaction, Size};

use crate::a11y::{FocusPriority, TreeBuilder, ak_rect, index_in_range, set_click_enabled, toggled};
use crate::dispatch::EventResponse;
use crate::overlay::menu::MenuPopup;
use crate::overlay::tooltip::TooltipPopup;
use crate::placement::{Placement, PlacementRequest, normalize_anchor, place_anchored};
use crate::style::{BuildMeasureCtx, MenuCatalog, MenuStyle, TooltipCatalog, TooltipStyle};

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
    pub shortcut: Option<String>,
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
    pub separator_ys: Vec<f32>,
    pub opened_input_ns: u64,
}

impl<M, A> PopupModel<M, A> {
    pub fn from_sections_measured(
        id: u64, menu: M, title: String, sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect, style: &MenuStyle, measure: &mut BuildMeasureCtx<'_>,
    ) -> Self {
        Self::from_sections_with(id, menu, title, sections, anchor_rect, style, |label, sc| {
            let lw = measure.measure(label, style.text.size, style.text.weight, None).width;
            let sw = sc.map_or(0.0, |s| {
                let st = style.shortcut_text;
                measure.measure(s, st.size, st.weight, None).width + 14.0
            });
            lw + sw + 44.0
        })
    }

    pub fn from_sections(
        id: u64, menu: M, title: String, sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect, style: &MenuStyle, opened_input_ns: u64,
    ) -> Self {
        let mut model =
            Self::from_sections_with(id, menu, title, sections, anchor_rect, style, |label, sc| {
                let chars = label.chars().count() + sc.map_or(0, |s| s.chars().count() + 3);
                chars as f32 * 7.2 + 44.0
            });
        model.opened_input_ns = opened_input_ns;
        model
    }

    fn from_sections_with(
        id: u64, menu: M, title: String, sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect, style: &MenuStyle, mut item_width: impl FnMut(&str, Option<&str>) -> f32,
    ) -> Self {
        let flat: Vec<Vec<_>> = sections
            .into_iter()
            .map(|s| s.into_iter().filter(|i| !i.label.is_empty()).collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .collect();
        let mut max_text_w = style.min_width - style.pad_x * 2.0;
        for section in &flat {
            for item in section {
                max_text_w = max_text_w.max(item_width(&item.label, item.shortcut.as_deref()));
            }
        }
        let width = (max_text_w + style.pad_x * 2.0).clamp(style.min_width, style.max_width);
        let row_w = (width - style.pad_x * 2.0).max(32.0);
        let (mut y, mut items, mut separator_ys) = (style.pad_y, Vec::new(), Vec::new());
        for (s_idx, section) in flat.into_iter().enumerate() {
            if s_idx > 0 {
                separator_ys.push(y + style.separator_height * 0.5);
                y += style.separator_height;
            }
            for item in section {
                items.push(PopupItemLayout {
                    index: items.len(),
                    rect: Rect::new(style.pad_x, y, row_w, style.row_height),
                    label: item.label, shortcut: item.shortcut,
                    enabled: item.enabled, selected: item.selected,
                    has_submenu: item.has_submenu, action: item.action,
                });
                y += style.row_height;
            }
        }
        let height = (y + style.pad_y).max(style.row_height + style.pad_y * 2.0);
        Self {
            id, kind: PopupKind::Menu { menu, title }, anchor_rect: normalize_anchor(anchor_rect),
            logical_size: [width.ceil() as u32, height.ceil() as u32], grab: true,
            items, separator_ys, opened_input_ns: 0,
        }
    }

    pub fn tooltip(
        id: u64, text: String, anchor_rect: Rect, style: &TooltipStyle, opened_input_ns: u64,
    ) -> Self {
        let est_w = (text.chars().count() as f32 * 6.8 + 18.0).clamp(44.0, 260.0);
        let est_h = (style.text.line_height + 10.0).max(24.0);
        Self {
            id, kind: PopupKind::Tooltip { text }, anchor_rect: normalize_anchor(anchor_rect),
            logical_size: [est_w.ceil() as u32, est_h.ceil() as u32], grab: false,
            items: Vec::new(), separator_ys: Vec::new(), opened_input_ns,
        }
    }

    pub(crate) fn placement(&self, viewport: Rect) -> Placement {
        let size =
            Size::new(self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32);
        place_anchored(PlacementRequest::new(self.anchor_rect, size, viewport))
    }

    pub fn placed_rect(&self, viewport: Rect) -> Rect { self.placement(viewport).rect }

    pub fn hit_item(&self, pos: [f32; 2]) -> Option<usize> {
        self.items.iter().find(|i| i.rect.contains(pos)).map(|i| i.index)
    }
}

#[derive(Clone, Debug)]
pub struct PopupStack<M, A> {
    menu: Option<PopupModel<M, A>>,
    tooltip: Option<PopupModel<M, A>>,
    next_id: u64,
}

impl<M, A> Default for PopupStack<M, A> {
    fn default() -> Self { Self { menu: None, tooltip: None, next_id: 1 } }
}

impl<M, A> PopupStack<M, A> {
    pub fn new() -> Self { Self::default() }
    pub fn menu(&self) -> Option<&PopupModel<M, A>> { self.menu.as_ref() }
    pub fn tooltip(&self) -> Option<&PopupModel<M, A>> { self.tooltip.as_ref() }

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
        anchor_rect: Rect, style: &MenuStyle, input_ns: u64,
    ) -> &PopupModel<M, A> {
        let id = self.alloc_id();
        self.tooltip = None;
        let model =
            PopupModel::from_sections(id, menu, title, sections, anchor_rect, style, input_ns);
        self.menu.insert(model)
    }

    pub fn open_tooltip(
        &mut self, text: String, anchor_rect: Rect, style: &TooltipStyle, input_ns: u64,
    ) -> bool {
        let same_tip = self.tooltip.as_ref().is_some_and(|e| {
            matches!(&e.kind, PopupKind::Tooltip { text: t } if t == &text)
                && (e.anchor_rect.x - anchor_rect.x).abs() < 1.0
                && (e.anchor_rect.y - anchor_rect.y).abs() < 1.0
        });
        if self.menu.is_some() || same_tip { return false; }
        let id = self.alloc_id();
        self.tooltip = Some(PopupModel::tooltip(id, text, anchor_rect, style, input_ns));
        true
    }

    pub fn close_menu(&mut self) -> bool { self.menu.take().is_some() }
    pub fn close_tooltip(&mut self) -> bool { self.tooltip.take().is_some() }

    pub fn dismiss_top(&mut self) -> (bool, bool) {
        if self.menu.take().is_some() { (true, true) } else { (self.tooltip.take().is_some(), false) }
    }

    pub fn dismiss_all(&mut self) -> (bool, bool) {
        (self.menu.take().is_some(), self.tooltip.take().is_some())
    }

    pub fn hit_menu_item(&self, pos: [f32; 2]) -> Option<usize> {
        self.menu.as_ref().and_then(|p| p.hit_item(pos))
    }

    pub fn activate_menu_item<Msg>(
        &mut self, index: usize, make_msg: impl FnOnce(A) -> Msg,
    ) -> EventResponse<Msg>
    where
        A: Clone,
    {
        let mut resp = EventResponse::default();
        let picked = self.menu.as_ref().and_then(|p| p.items.get(index))
            .filter(|i| i.enabled).map(|i| i.action.clone());
        if let Some(action) = picked {
            if let Some(action) = action { resp.messages.push(make_msg(action)); }
            self.menu = None;
            resp.popup_changed = true;
            resp.a11y_changed = true;
            resp.needs_rebuild = true;
            resp.consumed = true;
        }
        resp
    }

    pub fn scene<Th: MenuCatalog + TooltipCatalog>(
        popup: &PopupModel<M, A>, hovered_item: Option<usize>, theme: &Th, scale: f32,
    ) -> SceneTransaction {
        match &popup.kind {
            PopupKind::Menu { .. } => MenuPopup {
                class: <Th as MenuCatalog>::Class::default(), popup, hovered_item, scale,
            }.scene(theme),
            PopupKind::Tooltip { .. } => TooltipPopup {
                class: <Th as TooltipCatalog>::Class::default(), popup, scale,
            }.scene(theme),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PopupA11yIds {
    pub root: NodeId, pub menu: NodeId, pub item_base: u64, pub tooltip: NodeId,
}

impl PopupA11yIds {
    pub fn item_index(self, node: NodeId) -> Option<usize> {
        index_in_range(node, self.item_base, 512)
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
                PopupKind::Tooltip { .. } => "",
            };
            let mut menu = Node::new(Role::Menu);
            menu.set_label(title);
            menu.set_bounds(ak_rect(popup.placed_rect(vp_rect)));
            menu.set_expanded(true);
            menu.set_children(item_ids);
            tree.push_child(self.root, self.menu, menu);
            tree.request_focus(FocusPriority::POPUP, self.menu);
        }
        if let Some(tip) = stack.tooltip()
            && let PopupKind::Tooltip { text } = &tip.kind
        {
            let mut tooltip = Node::new(Role::Tooltip);
            tooltip.set_label(text.as_str());
            tooltip.set_bounds(ak_rect(tip.placed_rect(vp_rect)));
            tree.push_child(self.root, self.tooltip, tooltip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::Interaction;
    use crate::style::{DefaultClass, DefaultTheme, SurfaceTone, TextMeasureCache};
    use ctk_scene::TextMeasurer;

    #[test]
    fn popup_stack_opens_deduplicates_activates_and_emits_a11y() {
        let theme = DefaultTheme::dark();
        let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let mut stack: PopupStack<&str, u32> = PopupStack::new();

        assert!(stack.open_tooltip("Tip".into(), Rect::new(10.0, 20.0, 30.0, 20.0), &tip_style, 1));
        assert!(!stack.open_tooltip("Tip".into(), Rect::new(10.4, 20.2, 30.0, 20.0), &tip_style, 2));
        assert!(stack.tooltip().is_some());

        let sections = vec![vec![
            PopupItemSpec {
                label: "Disabled".into(), shortcut: None, enabled: false,
                selected: None, has_submenu: false, action: Some(1),
            },
            PopupItemSpec {
                label: "Save".into(), shortcut: Some("Ctrl+S".into()), enabled: true,
                selected: Some(true), has_submenu: false, action: Some(2),
            },
        ]];
        stack.open_menu(
            "file", "File".into(), sections, Rect::new(8.0, 40.0, 48.0, 24.0), &menu_style, 3,
        );
        assert!(stack.tooltip().is_none());
        assert_eq!(stack.open_menu_key(), Some(&"file"));
        assert!(!stack.open_tooltip(
            "Blocked".into(), Rect::new(10.0, 20.0, 10.0, 10.0), &tip_style, 4,
        ));

        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 100, tooltip: NodeId(3) };
        let mut tb = TreeBuilder::<u8>::new(NodeId(1), NodeId(1));
        ids.emit(&stack, [800.0, 600.0], |i| format!("item-{}", i.index), &mut tb);
        let built = tb.finish(Node::new(Role::Window));
        assert_eq!(built.update.focus, NodeId(2));
        assert_eq!(ids.item_index(NodeId(101)), Some(1));

        assert!(!stack.activate_menu_item(0, |a| a).consumed);
        let activated = stack.activate_menu_item(1, |a| a);
        assert!(activated.consumed && activated.popup_changed && activated.messages == vec![2]);
        assert!(stack.menu().is_none());

        struct WideMeasurer;
        impl TextMeasurer for WideMeasurer {
            fn measure(&mut self, text: &str, font_size: f32, _: f32, _: Option<f32>) -> Size {
                Size::new(text.len() as f32 * 10.0, font_size)
            }
        }
        let mut m = WideMeasurer;
        let mut cache = TextMeasureCache::new();
        let mut bctx = BuildMeasureCtx::new(&mut m, &mut cache);
        let measured = PopupModel::from_sections_measured(
            9, "m", "Menu".into(),
            vec![vec![PopupItemSpec {
                label: "Long Menu Action".into(), shortcut: Some("Ctrl+Shift+X".into()),
                enabled: true, selected: None, has_submenu: false, action: Some(1u32),
            }]],
            Rect::new(0.0, 0.0, 40.0, 24.0), &menu_style, &mut bctx,
        );
        assert!(measured.logical_size[0] as f32 >= menu_style.min_width);
    }
}
