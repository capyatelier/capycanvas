use std::hash::Hash;

use accesskit::{Node, NodeId, Role};
use ctk_scene::{IconId, Rect, SceneTransaction, Size, TextMeasureRequest, TextStyle};

use crate::a11y::{FocusPriority, TreeBuilder, ak_rect, keyed_node, set_click_enabled, toggled};
use crate::mount::{MountId, MountRegistry};
use crate::overlay::menu::MenuPopup;
use crate::overlay::tooltip::TooltipPopup;
use crate::placement::{Placement, PlacementRequest, PlacementSide, normalize_anchor, place_anchored};
use crate::style::{
    BuildMeasureCtx, MenuCatalog, MenuStyle, TooltipCatalog, TooltipStyle, with_shared_measurer,
};
use crate::text_edit::{
    KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_KP_ENTER, KEYSYM_LEFT,
    KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_SPACE, KEYSYM_UP, KeyPress,
};
use crate::update::Update;

pub const TOOLTIP_DELAY_NS: u64 = 500_000_000;

#[derive(Clone, Debug)]
pub enum PopupKind<M> {
    Menu { menu: M, title: String },
    Tooltip { text: String },
}

#[derive(Clone, Debug)]
pub struct PopupItemSpec<A> {
    pub label: String,
    pub icon: Option<IconId>,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub selected: Option<bool>,
    pub heading: bool,
    pub keep_open: bool,
    pub has_submenu: bool,
    pub submenu: Vec<Vec<PopupItemSpec<A>>>,
    pub action: Option<A>,
}

impl<A> PopupItemSpec<A> {
    pub fn command(label: impl Into<String>, action: Option<A>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            shortcut: None,
            enabled: true,
            selected: None,
            heading: false,
            keep_open: false,
            has_submenu: false,
            submenu: Vec::new(),
            action,
        }
    }

    pub fn is_interactive(&self) -> bool {
        self.enabled && !self.heading
    }
}

#[derive(Clone, Debug)]
pub struct PopupItemLayout<A> {
    pub index: usize,
    pub rect: Rect,
    pub label: String,
    pub icon: Option<IconId>,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub selected: Option<bool>,
    pub heading: bool,
    pub keep_open: bool,
    pub has_submenu: bool,
    pub submenu: Vec<Vec<PopupItemSpec<A>>>,
    pub action: Option<A>,
}

impl<A> PopupItemLayout<A> {
    pub fn is_interactive(&self) -> bool {
        self.enabled && !self.heading
    }
}

#[derive(Clone, Debug)]
pub struct PopupModel<M, A> {
    pub id: u64,
    pub kind: PopupKind<M>,
    pub anchor_rect: Rect,
    pub logical_size: [u32; 2],
    pub grab: bool,
    pub has_leading_gutter: bool,
    pub items: Vec<PopupItemLayout<A>>,
    pub separator_ys: Vec<f32>,
    pub opened_input_ns: u64,
}

impl<M, A> PopupModel<M, A> {
    pub fn from_sections_measured(
        id: u64,
        menu: M,
        title: String,
        sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect,
        style: &MenuStyle,
        measure: &mut BuildMeasureCtx<'_>,
    ) -> Self {
        Self::from_sections_with(id, menu, title, sections, anchor_rect, style, |label, sc, gutter, sub| {
            let lw = measure.measure(label, style.text.size, style.text.weight, None).width;
            let sw = sc.map_or(0.0, |s| {
                let st = style.shortcut_text;
                measure.measure(s, st.size, st.weight, None).width + 16.0
            });
            let lead = if gutter { style.icon_size + 14.0 } else { 10.0 };
            let trail = if sub { style.icon_size + 14.0 } else { 10.0 };
            lw + sw + lead + trail
        })
    }

    pub fn from_sections(
        id: u64,
        menu: M,
        title: String,
        sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect,
        style: &MenuStyle,
        opened_input_ns: u64,
    ) -> Self {
        let mut model = with_shared_measurer(|cached| {
            let mut bctx = cached.as_ctx();
            Self::from_sections_measured(id, menu, title, sections, anchor_rect, style, &mut bctx)
        });
        model.opened_input_ns = opened_input_ns;
        model
    }

    fn from_sections_with(
        id: u64,
        menu: M,
        title: String,
        sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect,
        style: &MenuStyle,
        mut item_width: impl FnMut(&str, Option<&str>, bool, bool) -> f32,
    ) -> Self {
        let flat: Vec<Vec<_>> = sections
            .into_iter()
            .map(|s| s.into_iter().filter(|i| !i.label.is_empty()).collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .collect();
        let has_leading_gutter = flat
            .iter()
            .flatten()
            .any(|item| !item.heading && (item.selected.is_some() || item.icon.is_some()));
        let mut max_text_w = style.min_width - style.pad_x * 2.0;
        for section in &flat {
            for item in section {
                let sub = item.has_submenu || !item.submenu.is_empty();
                max_text_w = max_text_w.max(item_width(
                    &item.label,
                    item.shortcut.as_deref(),
                    has_leading_gutter && !item.heading,
                    sub,
                ));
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
                let row_h = if item.heading { (style.row_height * 0.8).max(20.0) } else { style.row_height };
                let has_submenu = item.has_submenu || !item.submenu.is_empty();
                items.push(PopupItemLayout {
                    index: items.len(),
                    rect: Rect::new(style.pad_x, y, row_w, row_h),
                    label: item.label,
                    icon: item.icon,
                    shortcut: item.shortcut,
                    enabled: item.enabled && !item.heading,
                    selected: item.selected,
                    heading: item.heading,
                    keep_open: item.keep_open,
                    has_submenu,
                    submenu: item.submenu,
                    action: item.action,
                });
                y += row_h;
            }
        }
        let height = (y + style.pad_y).max(style.row_height + style.pad_y * 2.0);
        Self {
            id,
            kind: PopupKind::Menu { menu, title },
            anchor_rect: normalize_anchor(anchor_rect),
            logical_size: [width.ceil() as u32, height.ceil() as u32],
            grab: true,
            has_leading_gutter,
            items,
            separator_ys,
            opened_input_ns: 0,
        }
    }

    pub fn tooltip(
        id: u64,
        text: String,
        anchor_rect: Rect,
        style: &TooltipStyle,
        opened_input_ns: u64,
    ) -> Self {
        let max_text_w = (style.max_width - style.pad_x * 2.0).max(40.0);
        let measured = with_shared_measurer(|cached| {
            let ts = TextStyle::new(style.text.size)
                .with_weight(style.text.weight)
                .with_line_height(Some(style.text.line_height / style.text.size.max(1.0)));
            cached.measure(
                TextMeasureRequest::new(&text, ts)
                    .with_max_width(Some(max_text_w))
                    .with_max_lines(Some(4)),
            )
        });
        let w = (measured.width + style.pad_x * 2.0).clamp(44.0, style.max_width);
        let h = (measured.height + style.pad_y * 2.0).max(style.text.line_height + style.pad_y * 2.0);
        Self {
            id,
            kind: PopupKind::Tooltip { text },
            anchor_rect: normalize_anchor(anchor_rect),
            logical_size: [w.ceil() as u32, h.ceil() as u32],
            grab: false,
            has_leading_gutter: false,
            items: Vec::new(),
            separator_ys: Vec::new(),
            opened_input_ns,
        }
    }

    pub(crate) fn placement(&self, viewport: Rect) -> Placement {
        let size = Size::new(self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32);
        place_anchored(PlacementRequest::new(self.anchor_rect, size, viewport))
    }

    pub fn placed_rect(&self, viewport: Rect) -> Rect {
        self.placement(viewport).rect
    }

    pub fn hit_item(&self, pos: [f32; 2]) -> Option<usize> {
        self.items
            .iter()
            .find(|i| !i.heading && i.rect.contains(pos))
            .map(|i| i.index)
    }

    pub fn first_interactive(&self) -> Option<usize> {
        self.items.iter().find(|i| i.is_interactive()).map(|i| i.index)
    }

    pub fn last_interactive(&self) -> Option<usize> {
        self.items.iter().rev().find(|i| i.is_interactive()).map(|i| i.index)
    }

    pub fn step_interactive(&self, current: Option<usize>, forward: bool) -> Option<usize> {
        let enabled: Vec<usize> = self
            .items
            .iter()
            .filter(|i| i.is_interactive())
            .map(|i| i.index)
            .collect();
        if enabled.is_empty() {
            return None;
        }
        match current.and_then(|c| enabled.iter().position(|&idx| idx == c)) {
            Some(pos) if forward => Some(enabled[(pos + 1) % enabled.len()]),
            Some(pos) => Some(enabled[(pos + enabled.len() - 1) % enabled.len()]),
            None if forward => Some(enabled[0]),
            None => enabled.last().copied(),
        }
    }
}

#[derive(Clone, Debug)]
pub enum TooltipPhase<M, A> {
    Idle,
    Armed { text: String, anchor_rect: Rect, due_ns: u64 },
    Visible(PopupModel<M, A>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum MenuKeyOutcome<A> {
    Ignored,
    Moved(Option<usize>),
    OpenedSubmenu,
    ClosedSubmenu,
    ClosedAll,
    Activated { action: Option<A>, keep_open: bool },
}

#[derive(Clone, Debug)]
pub struct PopupStack<M, A> {
    menus: Vec<PopupModel<M, A>>,
    highlighted: Vec<Option<usize>>,
    opener: Option<(MountId, Option<NodeId>)>,
    tooltip: TooltipPhase<M, A>,
    next_id: u64,
    content_rev: u64,
}

impl<M, A> Default for PopupStack<M, A> {
    fn default() -> Self {
        Self {
            menus: Vec::new(),
            highlighted: Vec::new(),
            opener: None,
            tooltip: TooltipPhase::Idle,
            next_id: 1,
            content_rev: 1,
        }
    }
}

impl<M, A> PopupStack<M, A> {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn content_rev(&self) -> u64 {
        self.content_rev
    }

    fn bump_content_rev(&mut self) {
        self.content_rev = self.content_rev.wrapping_add(1).max(1);
    }

    pub fn menu(&self) -> Option<&PopupModel<M, A>> {
        self.menus.first()
    }

    pub fn top_menu(&self) -> Option<&PopupModel<M, A>> {
        self.menus.last()
    }

    pub fn cascade(&self) -> &[PopupModel<M, A>] {
        &self.menus
    }

    pub fn depth(&self) -> usize {
        self.menus.len()
    }

    pub fn opener(&self) -> Option<(MountId, Option<NodeId>)> {
        self.opener
    }

    pub fn highlighted_item(&self) -> Option<usize> {
        self.highlighted.last().copied().flatten()
    }

    pub fn set_highlighted_item(&mut self, index: Option<usize>) -> bool {
        let Some(slot) = self.highlighted.last_mut() else {
            return false;
        };
        if *slot == index {
            return false;
        }
        *slot = index;
        self.bump_content_rev();
        true
    }

    pub fn tooltip(&self) -> Option<&PopupModel<M, A>> {
        match &self.tooltip {
            TooltipPhase::Visible(model) => Some(model),
            TooltipPhase::Idle | TooltipPhase::Armed { .. } => None,
        }
    }

    pub fn next_timer_ns(&self) -> Option<u64> {
        match &self.tooltip {
            TooltipPhase::Armed { due_ns, .. } => Some(*due_ns),
            TooltipPhase::Idle | TooltipPhase::Visible(_) => None,
        }
    }

    pub fn open_menu_key(&self) -> Option<&M> {
        match self.menus.first().map(|p| &p.kind) {
            Some(PopupKind::Menu { menu, .. }) => Some(menu),
            _ => None,
        }
    }

    pub fn is_opener_stale<K: Eq + Hash + Clone>(&self, mounts: &MountRegistry<K>) -> bool {
        self.opener.is_some_and(|(mount, _)| !mounts.is_live(mount))
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn open_menu(
        &mut self,
        menu: M,
        title: String,
        sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor_rect: Rect,
        style: &MenuStyle,
        input_ns: u64,
    ) -> &PopupModel<M, A> {
        let id = self.alloc_id();
        self.tooltip = TooltipPhase::Idle;
        let model = PopupModel::from_sections(id, menu, title, sections, anchor_rect, style, input_ns);
        let initial_hi = model
            .items
            .iter()
            .find(|i| i.is_interactive() && i.selected == Some(true))
            .map(|i| i.index);
        self.menus.clear();
        self.highlighted.clear();
        self.menus.push(model);
        self.highlighted.push(initial_hi);
        self.opener = None;
        self.bump_content_rev();
        self.menus.first().unwrap()
    }

    pub fn set_opener(&mut self, opener: Option<(MountId, Option<NodeId>)>) {
        self.opener = opener;
    }

    pub fn open_submenu(
        &mut self,
        item_index: usize,
        style: &MenuStyle,
        viewport: Rect,
        now_ns: u64,
    ) -> bool
    where
        M: Clone,
        A: Clone,
    {
        let Some(parent) = self.menus.last() else {
            return false;
        };
        let Some(item) = parent.items.get(item_index).filter(|i| i.is_interactive() && !i.submenu.is_empty()) else {
            return false;
        };
        let PopupKind::Menu { menu, .. } = &parent.kind else {
            return false;
        };
        let parent_placed = parent.placed_rect(viewport);
        let anchor = item.rect.translate(parent_placed.x, parent_placed.y);
        let sub_menu = menu.clone();
        let sub_title = item.label.clone();
        let sub_sections = item.submenu.clone();
        let id = self.alloc_id();
        let mut model = PopupModel::from_sections(id, sub_menu, sub_title, sub_sections, anchor, style, now_ns);
        let req = PlacementRequest::new(
            anchor,
            Size::new(model.logical_size[0].max(1) as f32, model.logical_size[1].max(1) as f32),
            viewport,
        )
        .with_side(PlacementSide::Right);
        model.anchor_rect = place_anchored(req).rect;
        let first = model.first_interactive();
        self.menus.push(model);
        self.highlighted.push(first);
        self.bump_content_rev();
        true
    }

    pub fn close_submenu(&mut self) -> bool {
        if self.menus.len() <= 1 {
            return false;
        }
        self.menus.pop();
        self.highlighted.pop();
        self.bump_content_rev();
        true
    }

    pub fn arm_tooltip(&mut self, text: String, anchor_rect: Rect, now_ns: u64) -> bool {
        if !self.menus.is_empty() {
            return self.close_tooltip();
        }
        let same_visible = matches!(
            &self.tooltip,
            TooltipPhase::Visible(e)
                if matches!(&e.kind, PopupKind::Tooltip { text: t } if t == &text)
                    && (e.anchor_rect.x - anchor_rect.x).abs() < 1.0
                    && (e.anchor_rect.y - anchor_rect.y).abs() < 1.0
        );
        if same_visible {
            return false;
        }
        let same_armed = matches!(
            &self.tooltip,
            TooltipPhase::Armed { text: t, anchor_rect: a, .. }
                if t == &text
                    && (a.x - anchor_rect.x).abs() < 1.0
                    && (a.y - anchor_rect.y).abs() < 1.0
        );
        if same_armed {
            return false;
        }
        let was_visible = matches!(self.tooltip, TooltipPhase::Visible(_));
        self.tooltip = TooltipPhase::Armed {
            text,
            anchor_rect,
            due_ns: now_ns.saturating_add(TOOLTIP_DELAY_NS),
        };
        was_visible
    }

    pub fn tick_tooltip(&mut self, now_ns: u64, style: &TooltipStyle) -> bool {
        if !self.menus.is_empty() {
            return self.close_tooltip();
        }
        let ready = matches!(&self.tooltip, TooltipPhase::Armed { due_ns, .. } if now_ns >= *due_ns);
        if !ready {
            return false;
        }
        let TooltipPhase::Armed { text, anchor_rect, .. } =
            std::mem::replace(&mut self.tooltip, TooltipPhase::Idle)
        else {
            return false;
        };
        let id = self.alloc_id();
        self.tooltip = TooltipPhase::Visible(PopupModel::tooltip(id, text, anchor_rect, style, now_ns));
        self.bump_content_rev();
        true
    }

    pub fn open_tooltip(
        &mut self,
        text: String,
        anchor_rect: Rect,
        style: &TooltipStyle,
        input_ns: u64,
    ) -> bool {
        if !self.menus.is_empty() {
            return false;
        }
        let same_tip = self.tooltip().is_some_and(|e| {
            matches!(&e.kind, PopupKind::Tooltip { text: t } if t == &text)
                && (e.anchor_rect.x - anchor_rect.x).abs() < 1.0
                && (e.anchor_rect.y - anchor_rect.y).abs() < 1.0
        });
        if same_tip {
            return false;
        }
        let id = self.alloc_id();
        self.tooltip = TooltipPhase::Visible(PopupModel::tooltip(id, text, anchor_rect, style, input_ns));
        self.bump_content_rev();
        true
    }

    pub fn close_menu(&mut self) -> bool {
        if self.menus.is_empty() {
            return false;
        }
        self.menus.clear();
        self.highlighted.clear();
        self.opener = None;
        self.bump_content_rev();
        true
    }

    pub fn close_tooltip(&mut self) -> bool {
        let was_visible = matches!(self.tooltip, TooltipPhase::Visible(_));
        self.tooltip = TooltipPhase::Idle;
        if was_visible {
            self.bump_content_rev();
        }
        was_visible
    }

    pub fn dismiss_top(&mut self) -> (bool, bool) {
        if self.menus.len() > 1 {
            self.close_submenu();
            (true, false)
        } else if self.close_menu() {
            (true, true)
        } else {
            (self.close_tooltip(), false)
        }
    }

    pub fn dismiss_all(&mut self) -> (bool, bool) {
        (self.close_menu(), self.close_tooltip())
    }

    pub fn hit_menu_item(&self, pos: [f32; 2]) -> Option<usize> {
        self.top_menu().and_then(|p| p.hit_item(pos))
    }

    pub fn handle_menu_key(
        &mut self,
        key: &KeyPress,
        style: &MenuStyle,
        viewport: Rect,
        now_ns: u64,
    ) -> MenuKeyOutcome<A>
    where
        M: Clone,
        A: Clone,
    {
        let Some(top) = self.menus.last() else {
            return MenuKeyOutcome::Ignored;
        };
        let cur = self.highlighted.last().copied().flatten();
        match key.keysym {
            KEYSYM_DOWN => {
                let next = top.step_interactive(cur, true);
                self.set_highlighted_item(next);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_UP => {
                let next = top.step_interactive(cur, false);
                self.set_highlighted_item(next);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_HOME => {
                let next = top.first_interactive();
                self.set_highlighted_item(next);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_END => {
                let next = top.last_interactive();
                self.set_highlighted_item(next);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_RIGHT => {
                if let Some(idx) = cur
                    && self.open_submenu(idx, style, viewport, now_ns)
                {
                    MenuKeyOutcome::OpenedSubmenu
                } else {
                    MenuKeyOutcome::Moved(cur)
                }
            }
            KEYSYM_LEFT => {
                if self.close_submenu() {
                    MenuKeyOutcome::ClosedSubmenu
                } else {
                    MenuKeyOutcome::Moved(cur)
                }
            }
            KEYSYM_ESCAPE => {
                if self.close_submenu() {
                    MenuKeyOutcome::ClosedSubmenu
                } else {
                    self.close_menu();
                    MenuKeyOutcome::ClosedAll
                }
            }
            KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE => {
                let Some(idx) = cur.or_else(|| top.first_interactive()) else {
                    return MenuKeyOutcome::Ignored;
                };
                if top.items.get(idx).is_some_and(|i| i.is_interactive() && !i.submenu.is_empty()) {
                    self.open_submenu(idx, style, viewport, now_ns);
                    return MenuKeyOutcome::OpenedSubmenu;
                }
                let Some(item) = top.items.get(idx).filter(|i| i.is_interactive()) else {
                    return MenuKeyOutcome::Ignored;
                };
                let (action, keep_open) = (item.action.clone(), item.keep_open);
                if !keep_open {
                    self.close_menu();
                }
                MenuKeyOutcome::Activated { action, keep_open }
            }
            _ => MenuKeyOutcome::Ignored,
        }
    }

    pub fn activate_menu_item<Msg>(
        &mut self,
        index: usize,
        make_msg: impl FnOnce(A) -> Msg,
    ) -> Update<Msg>
    where
        A: Clone,
    {
        let Some(top) = self.menus.last() else {
            return Update::ignored();
        };
        let Some(item) = top.items.get(index).filter(|i| i.is_interactive()) else {
            return Update::ignored();
        };
        if !item.submenu.is_empty() && item.action.is_none() {
            return Update::consumed();
        }
        let (action, keep_open) = (item.action.clone(), item.keep_open);
        if !keep_open {
            self.close_menu();
        }
        let mut out = Update::consumed();
        if let Some(action) = action {
            out.push_intent(make_msg(action));
        }
        out
    }

    pub fn scene<Th: MenuCatalog + TooltipCatalog>(
        popup: &PopupModel<M, A>,
        hovered_item: Option<usize>,
        theme: &Th,
        scale: f32,
    ) -> SceneTransaction {
        match &popup.kind {
            PopupKind::Menu { .. } => MenuPopup {
                class: <Th as MenuCatalog>::Class::default(),
                popup,
                hovered_item,
                scale,
            }
            .scene(theme),
            PopupKind::Tooltip { .. } => TooltipPopup {
                class: <Th as TooltipCatalog>::Class::default(),
                popup,
                scale,
            }
            .scene(theme),
        }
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
    pub fn item_node_id<A>(
        self,
        generation: u64,
        item: &PopupItemLayout<A>,
        author_id: &str,
    ) -> NodeId {
        keyed_node(self.item_base, (generation, item.index, author_id))
    }

    pub fn resolve_item<M, A>(
        self,
        stack: &PopupStack<M, A>,
        node: NodeId,
        item_author_id: impl Fn(&PopupItemLayout<A>) -> String,
    ) -> Option<usize> {
        let popup = stack.top_menu()?;
        popup.items.iter().find_map(|item| {
            let author_id = item_author_id(item);
            (self.item_node_id(popup.id, item, &author_id) == node).then_some(item.index)
        })
    }

    pub fn emit<M, A, K: Copy + Eq + Hash>(
        self,
        stack: &PopupStack<M, A>,
        viewport: [f32; 2],
        item_author_id: impl Fn(&PopupItemLayout<A>) -> String,
        tree: &mut TreeBuilder<K>,
    ) {
        let vp_rect = Rect::new(0.0, 0.0, viewport[0], viewport[1]);
        if let Some(popup) = stack.top_menu() {
            let mut item_ids = Vec::with_capacity(popup.items.len());
            let mut focused_item_id = None;
            let highlighted = stack.highlighted_item();
            for item in &popup.items {
                let author_id = item_author_id(item);
                let iid = self.item_node_id(popup.id, item, &author_id);
                let role = if item.heading { Role::Heading } else { Role::MenuItem };
                let mut node = Node::new(role);
                node.set_author_id(author_id);
                node.set_label(item.label.as_str());
                node.set_bounds(ak_rect(item.rect));
                if !item.heading {
                    set_click_enabled(&mut node, item.enabled);
                    if let Some(sel) = item.selected {
                        node.set_toggled(toggled(sel));
                    }
                }
                if tree.push_node(iid, node) {
                    item_ids.push(iid);
                    if highlighted == Some(item.index) {
                        focused_item_id = Some(iid);
                    }
                }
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
            let focus_node = focused_item_id.unwrap_or(self.menu);
            tree.request_focus(FocusPriority::POPUP, focus_node);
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
    use crate::text_edit::KeyModifiers;
    use ctk_scene::TextMeasurer;

    #[test]
    fn popup_stack_arm_tooltip_waits_500ms_and_navigates_submenus() {
        let theme = DefaultTheme::dark();
        let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let mut stack: PopupStack<&str, u32> = PopupStack::new();

        assert!(!stack.arm_tooltip("Tip".into(), Rect::new(10.0, 20.0, 30.0, 20.0), 1_000));
        assert!(stack.tooltip().is_none());
        assert_eq!(stack.next_timer_ns(), Some(1_000 + TOOLTIP_DELAY_NS));
        assert!(!stack.tick_tooltip(1_000 + TOOLTIP_DELAY_NS - 1, &tip_style));
        assert!(stack.tick_tooltip(1_000 + TOOLTIP_DELAY_NS, &tip_style));
        assert!(stack.tooltip().is_some());
        assert_eq!(stack.next_timer_ns(), None);

        let sub = PopupItemSpec::command("Gaussian Blur", Some(99));
        let mut filter_item = PopupItemSpec::command("Blur", None);
        filter_item.submenu = vec![vec![sub]];
        filter_item.has_submenu = true;
        let mut disabled = PopupItemSpec::command("Disabled", Some(1));
        disabled.enabled = false;
        let mut heading = PopupItemSpec::command("Filters", None);
        heading.heading = true;
        let mut save = PopupItemSpec::command("Save", Some(2));
        save.shortcut = Some("Ctrl+S".into());
        save.selected = Some(true);

        stack.open_menu(
            "file",
            "File".into(),
            vec![vec![heading, disabled, save, filter_item]],
            Rect::new(8.0, 40.0, 48.0, 24.0),
            &menu_style,
            3,
        );
        assert!(stack.tooltip().is_none());
        assert_eq!(stack.highlighted_item(), Some(2));

        let key = |ks| KeyPress { keysym: ks, utf8: String::new(), modifiers: KeyModifiers::default() };
        let vp = Rect::new(0.0, 0.0, 800.0, 600.0);
        assert_eq!(
            stack.handle_menu_key(&key(KEYSYM_DOWN), &menu_style, vp, 10),
            MenuKeyOutcome::Moved(Some(3))
        );
        assert_eq!(
            stack.handle_menu_key(&key(KEYSYM_RIGHT), &menu_style, vp, 11),
            MenuKeyOutcome::OpenedSubmenu
        );
        assert_eq!(stack.depth(), 2);
        assert_eq!(
            stack.handle_menu_key(&key(KEYSYM_LEFT), &menu_style, vp, 12),
            MenuKeyOutcome::ClosedSubmenu
        );
        assert_eq!(stack.depth(), 1);
        assert_eq!(
            stack.handle_menu_key(&key(KEYSYM_UP), &menu_style, vp, 13),
            MenuKeyOutcome::Moved(Some(2))
        );
        assert_eq!(
            stack.handle_menu_key(&key(KEYSYM_RETURN), &menu_style, vp, 14),
            MenuKeyOutcome::Activated { action: Some(2), keep_open: false }
        );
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
            9,
            "m",
            "Menu".into(),
            vec![vec![PopupItemSpec::command("Long Menu Action", Some(1u32))]],
            Rect::new(0.0, 0.0, 40.0, 24.0),
            &menu_style,
            &mut bctx,
        );
        assert!(measured.logical_size[0] as f32 >= menu_style.min_width);
    }
}
