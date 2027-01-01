use std::hash::Hash;
use std::sync::Arc;

use accesskit::{Action, HasPopup, Node, NodeId, Role};
use ctk_scene::{IconId, PopupOutline, PopupPointer, Rect, SceneTransaction, Size, TextMeasureRequest, TextStyle};

use crate::{PointerPhase, PointerSource, ScrollExtent};
use contact_gestures::{Axis, Contacts, ControlMotion, Intent, Phase, Policy};
use crate::a11y::{FocusPriority, TreeBuilder, ak_rect, set_click_enabled, toggled};
use crate::mount::{MountId, MountRegistry};
use crate::overlay::fade::PopupFade;
use crate::overlay::menu::MenuPopup;
use crate::placement::{Placement, PlacementRequest, PlacementSide, PlacementAlign, normalize_anchor, place_anchored};
use crate::style::{
    BuildMeasureCtx, MenuCatalog, MenuStyle, TooltipStyle, with_shared_measurer,
};
use crate::overlay::tooltip::{TooltipContent, TooltipLayout};
use crate::text_edit::{
    KEYSYM_DOWN, KEYSYM_END, KEYSYM_ESCAPE, KEYSYM_HOME, KEYSYM_KP_ENTER, KEYSYM_LEFT,
    KEYSYM_PAGE_DOWN, KEYSYM_PAGE_UP, KEYSYM_RETURN, KEYSYM_RIGHT, KEYSYM_SPACE, KEYSYM_UP, KeyPress,
};
use crate::update::Update;

pub const TOOLTIP_DELAY_NS: u64 = 500_000_000;
pub const TOOLTIP_ANCHOR_GAP: f32 = 4.0;
const PICTURE_ROW_PAD: f32 = 6.0;

#[derive(Clone, Debug)]
pub enum PopupKind<M> {
    Menu { menu: M, title: String },
    Tooltip(TooltipContent),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChoiceIndicator { Check(bool), Radio(bool) }

impl ChoiceIndicator {
    pub fn active(self) -> bool { match self { Self::Check(active) | Self::Radio(active) => active } }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupPicture { pub key: u64, pub texture: Option<u64>, pub uv: [f32; 4], pub size: [f32; 2], pub above: bool }

#[derive(Clone, Debug, PartialEq)]
pub struct PopupItemSpec<A> {
    pub label: String,
    pub detail: Option<String>,
    pub picture: Option<PopupPicture>,
    pub icon: Option<IconId>,
    pub icon_mark: Option<String>,
    pub filled_icon_choice: bool,
    pub shortcut: Option<String>,
    pub tooltip: Option<TooltipContent>,
    pub enabled: bool,
    pub selected: Option<ChoiceIndicator>,
    pub heading: bool,
    pub keep_open: bool,
    pub has_submenu: bool,
    pub submenu: Vec<Vec<PopupItemSpec<A>>>,
    pub action: Option<A>,
}

impl<A> PopupItemSpec<A> {
    pub fn is_filled(&self) -> bool { self.filled_icon_choice && self.selected.is_some_and(ChoiceIndicator::active) }
    pub fn is_check_row(&self) -> bool { self.keep_open && matches!(self.selected, Some(crate::ChoiceIndicator::Check(_))) }

    pub fn command(label: impl Into<String>, action: Option<A>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            picture: None,
            icon: None,
            icon_mark: None,
            filled_icon_choice: false,
            shortcut: None,
            tooltip: None,
            enabled: true,
            selected: None,
            heading: false,
            keep_open: false,
            has_submenu: false,
            submenu: Vec::new(),
            action,
        }
    }

    pub fn heading(label: impl Into<String>) -> Self {
        Self { enabled: false, heading: true, ..Self::command(label, None) }
    }

    pub fn is_interactive(&self) -> bool {
        self.enabled && !self.heading
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopupItemLayout<A> {
    pub index: usize, pub rect: Rect, pub icon: Option<IconId>, pub indicator_gutter: bool,
    section: usize, spec: PopupItemSpec<A>,
}

impl<A> std::ops::Deref for PopupItemLayout<A> {
    type Target = PopupItemSpec<A>;
    fn deref(&self) -> &Self::Target { &self.spec }
}

pub struct PopoverSurface { pub outline: PopupOutline }

impl PopoverSurface {
    pub(super) fn new(rect: Rect, pointer: Option<PopupPointer>, style: &MenuStyle) -> Self {
        Self { outline: PopupOutline { rect, shape: style.surface_shape,
            radius: style.surface.radius.min(rect.width.min(rect.height) * 0.5), pointer } }
    }

    pub fn place(anchor: Rect, size: Size, viewport: Rect, margin: f32, style: &MenuStyle) -> Self {
        Self::place_with_x(anchor, size, viewport, margin, style, None)
    }

    pub fn place_with_x(anchor: Rect, size: Size, viewport: Rect, margin: f32, style: &MenuStyle, x: Option<f32>) -> Self {
        let inset = margin.min((viewport.width.min(viewport.height) - 1.).max(0.) * 0.5);
        let available = viewport.expand(-inset);
        let size = Size::new(size.width.min(available.width), size.height.min(available.height));
        let mut at = place_anchored(PlacementRequest::new(anchor, size, available)
            .with_align(style.anchor_align).with_gap(anchored_gap(anchor, style)));
        if let Some(x) = x && matches!(at.side, PlacementSide::Top | PlacementSide::Bottom) {
            at.rect.x = x.clamp(available.x, (available.max_x() - at.rect.width).max(available.x));
        }
        Self::new(at.rect, menu_pointer(at, anchor, style), style)
    }

    pub fn ink_bounds(&self, style: &MenuStyle) -> Rect {
        let mut rect = self.outline.rect;
        let shadow = style.surface.shadow;
        if shadow.color.0[3] > 0. && shadow.blur_radius > 0. {
            rect = rect.union(self.outline.rect.shadow_bounds(shadow.offset, shadow.blur_radius, 0.));
        }
        self.outline.pointer.map_or(rect, |p| rect.union(p.bounds()))
    }

    pub fn paint<T, O>(&self, ctx: &mut crate::PaintCtx<'_, T, O>, base: &MenuStyle) {
        ctx.popover_glass(self.outline, base.background_clip, base.surface, base.surface_glass);
    }
}

fn anchored_gap(anchor: Rect, style: &MenuStyle) -> f32 {
    let point = anchor.width <= 1. && anchor.height <= 1.;
    if point && !style.has_pointer { 0. } else { style.anchor_gap }
}

fn menu_pointer(placement: Placement, anchor: Rect, style: &MenuStyle) -> Option<PopupPointer> {
    if !style.has_pointer { return None; }
    let body = placement.rect;
    let vertical = matches!(placement.side, PlacementSide::Top | PlacementSide::Bottom);
    let (start, span, center) = if vertical {
        (body.x, body.width, anchor.x + anchor.width * 0.5)
    } else {
        (body.y, body.height, anchor.y + anchor.height * 0.5)
    };
    let space = match placement.side {
        PlacementSide::Bottom => body.y - anchor.max_y(),
        PlacementSide::Top => anchor.y - body.max_y(),
        PlacementSide::Right => body.x - anchor.max_x(),
        PlacementSide::Left => anchor.x - body.max_x(),
    };
    let r = style.anchor_gap.min(space).min(span * 0.5);
    if r <= 0. { return None; }
    let inset = (style.surface.radius + r).min(span * 0.5);
    let across = center.floor().clamp(start + inset, start + span - inset);
    let (base, tip) = match placement.side {
        PlacementSide::Bottom => ([across, body.y], [across, body.y-r]),
        PlacementSide::Top => ([across, body.max_y()], [across, body.max_y()+r]),
        PlacementSide::Right => ([body.x, across], [body.x-r, across]),
        PlacementSide::Left => ([body.max_x(), across], [body.max_x()+r, across]),
    };
    let half_width = r * r / (r + style.surface.border.width.max(0.));
    Some(PopupPointer { base, tip, half_width })
}


#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum MenuHighlight {
    #[default]
    None,
    Anchor(usize),
    Pointer(usize),
    Keyboard(Option<usize>),
}

impl MenuHighlight {
    fn index(self) -> Option<usize> {
        match self {
            Self::None => None,
            Self::Anchor(i) | Self::Pointer(i) => Some(i),
            Self::Keyboard(i) => i,
        }
    }

    pub(super) fn painted(self) -> Option<usize> {
        match self {
            Self::None | Self::Anchor(_) => None,
            Self::Pointer(i) => Some(i),
            Self::Keyboard(i) => i,
        }
    }

    pub(super) fn keyboard(self) -> bool {
        matches!(self, Self::Keyboard(_))
    }

    fn remap(self, index: Option<usize>) -> Self {
        match self {
            Self::None => Self::None,
            Self::Anchor(_) => index.map_or(Self::None, Self::Anchor),
            Self::Pointer(_) => index.map_or(Self::None, Self::Pointer),
            Self::Keyboard(_) => Self::Keyboard(index),
        }
    }

    fn active(index: Option<usize>, keyboard: bool) -> Self {
        if keyboard {
            Self::Keyboard(index)
        } else {
            index.map_or(Self::None, Self::Pointer)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupAnchor {
    pub rect: Rect,
    pub side: PlacementSide,
}

impl From<Rect> for PopupAnchor {
    fn from(rect: Rect) -> Self { Self { rect, side: PlacementSide::Bottom } }
}

#[derive(Clone, Debug)]
pub struct PopupModel<M, A> {
    pub id: u64,
    rows_id: u64,
    pub kind: PopupKind<M>,
    pub anchor_rect: Rect,
    pub placement_side: PlacementSide,
    pub placement_gap: f32,
    pub placement_align: PlacementAlign,
    pub logical_size: [u32; 2],
    natural_size: [u32; 2],
    pub(crate) scroll_y: f32,
    pub grab: bool,
    pub has_leading_gutter: bool,
    highlight: MenuHighlight,
    page: bool,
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
        let mut item_width = |label: &str, sc: Option<&str>, heading: bool, gutter_slots: u8, sub: bool| {
            let lw = if heading {
                measure.measure(label, style.shortcut_text.size, 600.0, None).width
            } else {
                measure.measure(label, style.text.size, style.text.weight, None).width
            };
            let sw = sc.map_or(0.0, |s| {
                let st = style.shortcut_text;
                measure.measure(s, st.size, st.weight, None).width + style.shortcut_gap
            });
            let trail = if sub { style.icon_size + 6. } else { sw };
            lw + style.label_offset(gutter_slots) + trail + style.item_pad_x
        };

        let flat: Vec<Vec<_>> = sections
            .into_iter()
            .map(|s| s.into_iter().filter(|i| !i.label.is_empty()).collect::<Vec<_>>())
            .filter(|v| !v.is_empty())
            .collect();
        let check_row = |item: &PopupItemSpec<A>| style.check_row.filter(|_| item.is_check_row());
        let in_gutter = |item: &PopupItemSpec<A>| !item.heading && !item.filled_icon_choice && check_row(item).is_none();
        let has_leading_gutter = flat.iter().flatten().any(|i| i.selected.is_some() && in_gutter(i));
        let inline_icon = |item: &PopupItemSpec<A>| item.icon.filter(|_| !style.label_list && !item.heading && (item.filled_icon_choice || item.selected.is_none()));
        let mut max_text_w = style.min_width - style.pad_x * 2.0;
        for item in flat.iter().flatten() {
            let sub = item.has_submenu || !item.submenu.is_empty();
            let slots = if item.heading { 0 } else { u8::from(has_leading_gutter && !item.filled_icon_choice) + u8::from(inline_icon(item).is_some()) };
            let picture = item.picture.filter(|_| !item.heading);
            let slots = if picture.is_some() { 0 } else { slots };
            let text = item_width(&item.label, item.shortcut.as_deref(), item.heading, slots, sub)
                .max(item.detail.as_ref().map_or(0.0, |detail| item_width(detail, None, false, slots, false)));
            max_text_w = max_text_w.max(match picture {
                Some(picture) if picture.above => 2.0 * (picture.size[0] + 2.0 * style.item_pad_x),
                Some(picture) => text + picture.size[0] + style.shortcut_gap,
                None => text,
            });
        }
        let min_width = if style.label_list { style.min_width.max(anchor_rect.width) } else { style.min_width };
        let width = (max_text_w + style.pad_x * 2.0).clamp(min_width, style.max_width.max(min_width));
        let row_w = (width - style.pad_x * 2.0).max(32.0);
        let (mut y, mut items, mut separator_ys) = (style.pad_y, Vec::new(), Vec::new());
        let mut detail_height = |detail: &str, width: f32| {
            measure.measure_styled(TextMeasureRequest::new(detail, TextStyle::from(style.shortcut_text)).with_max_width(Some(width))).height
        };
        for (s_idx, section) in flat.into_iter().enumerate() {
            if s_idx > 0 {
                separator_ys.push(y + style.separator_height * 0.5);
                y += style.separator_height;
            }
            let columns = 1 + usize::from(section.iter().any(|item| item.picture.is_some_and(|picture| picture.above)));
            let (cell_w, count) = (row_w / columns as f32, section.len());
            for (position, item) in section.into_iter().enumerate() {
                let row_h = match item.picture {
                    _ if item.heading => (style.row_height * 0.8).max(20.0),
                    Some(picture) if picture.above => picture.size[1] + style.text.line_height + style.item_pad_x,
                    Some(picture) => picture.size[1].max(style.text.line_height + item.detail.as_ref().map_or(0.0, |detail|
                        detail_height(detail, cell_w - style.label_offset(0) - picture.size[0] - style.shortcut_gap - style.item_pad_x))) + PICTURE_ROW_PAD,
                    None => check_row(&item).map_or(style.row_height, |row| row.height),
                };
                let has_submenu = item.has_submenu || !item.submenu.is_empty();
                items.push(PopupItemLayout {
                    index: items.len(),
                    rect: Rect::new(style.pad_x + (position % columns) as f32 * cell_w, y, cell_w, row_h),
                    section: s_idx, icon: inline_icon(&item),
                    indicator_gutter: has_leading_gutter && in_gutter(&item),
                    spec: PopupItemSpec { enabled: item.enabled && !item.heading, has_submenu, ..item },
                });
                if (position + 1) % columns == 0 || position + 1 == count { y += row_h; }
            }
        }
        let height = (y + style.pad_y).max(style.row_height + style.pad_y * 2.0);
        Self {
            id,
            rows_id: id,
            kind: PopupKind::Menu { menu, title },
            anchor_rect: normalize_anchor(anchor_rect),
            placement_side: PlacementSide::Bottom,
            placement_gap: anchored_gap(normalize_anchor(anchor_rect), style),
            placement_align: style.anchor_align,
            logical_size: [width.ceil() as u32, height.ceil() as u32],
            natural_size: [width.ceil() as u32, height.ceil() as u32],
            scroll_y: 0.0,
            grab: true,
            has_leading_gutter,
            highlight: Default::default(),
            page: false,
            items,
            separator_ys,
            opened_input_ns: 0,
        }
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

    pub fn tooltip(
        id: u64,
        content: TooltipContent,
        anchor_rect: Rect,
        style: &TooltipStyle,
        opened_input_ns: u64,
    ) -> Self {
        Self::tooltip_at(id, content, anchor_rect, PlacementSide::Bottom, PlacementAlign::Center, style, opened_input_ns)
    }

    fn tooltip_at(
        id: u64,
        content: TooltipContent,
        anchor_rect: Rect,
        placement_side: PlacementSide,
        placement_align: PlacementAlign,
        style: &TooltipStyle,
        opened_input_ns: u64,
    ) -> Self {
        let size = TooltipLayout::new(&content, style).size;
        Self {
            id,
            rows_id: id,
            kind: PopupKind::Tooltip(content),
            anchor_rect: normalize_anchor(anchor_rect),
            placement_side,
            placement_gap: TOOLTIP_ANCHOR_GAP,
            placement_align,
            logical_size: size,
            natural_size: size,
            scroll_y: 0.0,
            grab: false,
            has_leading_gutter: false,
            highlight: Default::default(),
            page: false,
            items: Vec::new(),
            separator_ys: Vec::new(),
            opened_input_ns,
        }
    }

    fn fit_viewport(&mut self, viewport: Rect) -> bool {
        let available_height = match self.placement_side {
            PlacementSide::Bottom | PlacementSide::Top =>
                (viewport.max_y() - self.anchor_rect.max_y()).max(self.anchor_rect.y - viewport.y).min(viewport.height),
            PlacementSide::Left | PlacementSide::Right => viewport.height,
        };
        let available_height = available_height - self.placement_gap;
        let width = self.natural_size[0].min(viewport.width.floor().max(1.0) as u32);
        let height = self.natural_size[1].min(available_height.floor().max(1.0) as u32);
        if self.logical_size == [width, height] { return false; }
        let before = std::mem::replace(&mut self.logical_size, [width, height])[0];
        if let Some(pad) = self.items.first().map(|item| item.rect.x) {
            let row = |width: f32| (width - pad * 2.0).max(0.0);
            let squeeze = row(width as f32) / row(before as f32).max(1.0);
            for item in &mut self.items { (item.rect.x, item.rect.width) = (pad + (item.rect.x - pad) * squeeze, item.rect.width * squeeze); }
        }
        self.scroll_to(self.scroll_y);
        true
    }

    fn scroll_to(&mut self, y: f32) -> bool {
        if !y.is_finite() { return false; }
        let size = |[w, h]: [u32; 2]| Size::new(w as f32, h as f32);
        let next = ScrollExtent::new(size(self.logical_size), size(self.natural_size), [0.0, y]).offset[1];
        if self.scroll_y == next { return false; }
        self.scroll_y = next;
        true
    }

    fn reveal(&mut self, index: usize) -> bool {
        let Some(row) = self.items.get(index) else { return false };
        let view = self.row_viewport();
        let top = row.rect.y - view.y;
        let bottom = row.rect.max_y() - view.max_y();
        self.scroll_to(self.scroll_y.max(bottom).min(top))
    }

    fn initial_reveal(&self) -> Option<usize> {
        let first_section = self.items.iter().find(|i| i.is_interactive())?.section;
        let leads_with_choices = self
            .items
            .iter()
            .any(|i| i.section == first_section && matches!(i.selected, Some(ChoiceIndicator::Radio(_))));
        leads_with_choices.then(|| {
            self.items
                .iter()
                .find(|i| i.is_interactive() && i.selected == Some(ChoiceIndicator::Radio(true)))
                .map(|i| i.index)
        })?
    }

    pub(crate) fn placement(&self, viewport: Rect) -> Placement {
        let size = Size::new(self.logical_size[0].max(1) as f32, self.logical_size[1].max(1) as f32);
        place_anchored(
            PlacementRequest::new(self.anchor_rect, size, viewport)
                .with_side(self.placement_side)
                .with_gap(self.placement_gap)
                .with_align(self.placement_align),
        )
    }

    pub fn placed_rect(&self, viewport: Rect) -> Rect {
        self.placement(viewport).rect
    }

    pub(super) fn row_viewport(&self) -> Rect {
        let [w, h] = self.logical_size.map(|v| v as f32);
        let inset = self.items.first().map_or(0., |r| r.rect.y).min(h * 0.5);
        Rect::new(0., inset, w, h - 2. * inset)
    }

    pub(super) fn row_clip(&self, pane: Rect) -> Rect {
        self.row_viewport().translate(pane.x, pane.y).intersect(pane)
    }

    fn hit_item(&self, pos: [f32; 2]) -> Option<usize> {
        if !self.row_viewport().contains(pos) { return None; }
        self.items
            .iter()
            .find(|i| i.is_interactive() && i.rect.contains([pos[0], pos[1] + self.scroll_y]))
            .map(|i| i.index)
    }

    pub fn keyboard_focus(&self) -> bool {
        self.highlight.keyboard()
    }

    pub(super) fn painted_highlight(&self) -> Option<usize> {
        self.highlight.painted()
    }

    pub fn first_interactive(&self) -> Option<usize> {
        self.items.iter().find(|i| i.is_interactive()).map(|i| i.index)
    }

    pub fn last_interactive(&self) -> Option<usize> {
        self.items.iter().rev().find(|i| i.is_interactive()).map(|i| i.index)
    }

    pub fn step_interactive(&self, current: Option<usize>, forward: bool) -> Option<usize> {
        let column = current.and_then(|index| self.items.get(index)).map(|item| item.rect.x);
        step_among(|| self.items.iter().filter(|item| item.is_interactive() && column.is_none_or(|x| item.rect.x == x)).map(|i| i.index), current, forward)
    }
}

pub(super) fn step_among<I: DoubleEndedIterator<Item = usize>>(rows: impl Fn() -> I, current: Option<usize>, forward: bool) -> Option<usize> {
    if forward {
        rows().find(|&row| current.is_none_or(|at| row > at)).or_else(|| rows().next())
    } else {
        rows().rev().find(|&row| current.is_none_or(|at| row < at)).or_else(|| rows().next_back())
    }
}

impl<M, A> PopupModel<M, A> {
    fn beside(&self, current: Option<usize>, forward: bool) -> Option<usize> {
        let index = current?;
        let next = if forward { index + 1 } else { index.checked_sub(1)? };
        let row = self.items.get(index)?.rect.y;
        self.items.get(next).filter(|item| item.rect.y == row && item.is_interactive()).map(|item| item.index)
    }
}

#[derive(Clone, Debug)]
pub enum TooltipPhase<M, A> {
    Idle,
    Armed { content: TooltipContent, anchor_rect: Rect, side: PlacementSide, align: PlacementAlign, due_ns: u64 },
    Browsing { until_ns: u64 },
    Visible(PopupModel<M, A>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MenuTooltipKey {
    pane: u64,
    rows_id: u64,
    row: usize,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuTouchAction {
    Activate { level: usize, row: usize },
    Dismiss,
}

#[derive(Clone, Debug)]
struct MenuTouch {
    source: PointerSource,
    origin: [f32; 2],
    policy: Policy,
    hold_due_ns: Option<u64>,
    target: Option<MenuTouchTarget>,
    left: bool,
    contacts: Contacts,
    palm: crate::PalmTouch,
}

#[derive(Clone, Copy, Debug)]
struct MenuTouchTarget {
    pane: u64,
    rows_id: u64,
    row: Option<usize>,
    start_scroll: f32,
    has_tooltip: bool,
}

#[derive(Clone, Copy, Debug)]
struct MenuPaneFrame {
    level: usize,
    placed: Rect,
    outline: PopupOutline,
    translation: [f32; 2],
    scale: f32,
}

#[derive(Clone, Debug)]
struct PopupExit<M, A> { menus: Vec<PopupModel<M, A>>, fade: PopupFade }

#[derive(Clone, Copy, Debug)]
struct PopupMorph { from: Rect, bounds: Rect, travel: f32, settle: crate::DragSettle, now_ns: u64 }

impl PopupMorph {
    fn new(from: Rect, to: Rect, bounds: Rect, spring: crate::SpringParams, now_ns: u64) -> Option<Self> {
        let travel = [from.x - to.x, from.y - to.y, from.width - to.width, from.height - to.height].into_iter().map(f32::abs).fold(0.0, f32::max);
        let mut settle = crate::DragSettle::at(-travel);
        settle.spring_to(&crate::settle::free_spec(spring), -travel, 0.0, 0.0, now_ns, false);
        (travel >= 0.5).then_some(Self { from, bounds, travel, settle, now_ns })
    }

    fn placed(morph: Option<Self>, level: usize, at: Placement) -> Placement {
        let Some(morph) = morph.filter(|_| level == 0) else { return at };
        let progress = 1.0 + morph.settle.sample(morph.now_ns) / morph.travel;
        let lerp = |a: f32, b: f32| a + (b - a) * progress;
        let (from, to) = (morph.from, at.rect);
        Placement { rect: Rect::new(lerp(from.x, to.x), lerp(from.y, to.y), lerp(from.width, to.width), lerp(from.height, to.height)), ..at }
    }
}

#[derive(Clone, Debug)]
pub struct PopupStack<M, A> {
    menus: Vec<PopupModel<M, A>>,
    prefer_pages: bool,
    touch: Option<MenuTouch>,
    pointer: Option<[f32; 2]>,
    opener: Option<(MountId, Option<NodeId>)>,
    entrance: Option<PopupFade>,
    morph: Option<PopupMorph>,
    exit: Option<PopupExit<M, A>>,
    hint: Option<PopupFade>,
    reduced_motion: bool,
    tooltip: TooltipPhase<M, A>,
    menu_tooltip: Option<MenuTooltipKey>,
    tooltip_from_menu: bool,
    last_style: Option<MenuStyle>,
    last_viewport: Option<Rect>,
    next_id: u64,
    menu_surface_id: u64,
    content_rev: u64,
    corner_curve: ctk_scene::CornerCurve,
}

impl<M, A> PopupStack<M, A> {
    pub fn new(corner_curve: ctk_scene::CornerCurve) -> Self {
        Self {
            menus: Vec::new(),
            prefer_pages: false,
            touch: None,
            pointer: None,
            opener: None,
            entrance: None,
            morph: None,
            exit: None,
            hint: None,
            reduced_motion: false,
            tooltip: TooltipPhase::Idle,
            menu_tooltip: None,
            tooltip_from_menu: false,
            last_style: None,
            last_viewport: None,
            next_id: 1,
            menu_surface_id: 0,
            content_rev: 1,
            corner_curve,
        }
    }

    pub fn corner_curve(&self) -> ctk_scene::CornerCurve {
        self.corner_curve
    }

    pub fn set_viewport(&mut self, viewport: Rect)
    where M: Clone, A: Clone,
    {
        if self.last_viewport.replace(viewport) == Some(viewport) { return; }
        if let Some(root) = self.menus.first_mut() {
            root.fit_viewport(viewport);
            self.bump_content_rev();
        }
        if self.depth() < 2 {
            if let Some(root) = self.menus.first_mut() && root.highlight.keyboard() && let Some(i) = root.highlight.index() {
                root.reveal(i);
            }
            return;
        }
        let children = self.menus.split_off(1);
        for old in children {
            let parent = self.menus.last_mut().unwrap();
            let Some(opener) = parent.highlight.index() else { break };
            parent.reveal(opener);
            if !self.open_submenu_with_mode(opener, old.highlight.keyboard(), true) { break; }
            let pane = self.menus.last_mut().unwrap();
            pane.id = old.id;
            if pane.page == old.page { pane.rows_id = old.rows_id; }
            pane.scroll_to(old.scroll_y);
            pane.highlight = old.highlight.remap(old.highlight.index().filter(|i| *i < pane.items.len()));
            if pane.highlight.keyboard() && let Some(i) = pane.highlight.index() { pane.reveal(i); }
        }
    }

    pub fn prefer_submenu_pages(&mut self, prefer: bool) {
        self.prefer_pages = prefer;
    }

    pub fn content_rev(&self) -> u64 {
        self.content_rev
    }

    fn bump_content_rev(&mut self) {
        self.content_rev = self.content_rev.wrapping_add(1).max(1);
    }

    pub fn top_menu(&self) -> Option<&PopupModel<M, A>> {
        self.menus.last()
    }

    pub fn root_menu(&self) -> Option<&PopupModel<M, A>> {
        self.menus.first()
    }

    pub fn menu_at(&self, level: usize) -> Option<&PopupModel<M, A>> {
        self.menus.get(level)
    }

    fn visible_menus(&self) -> impl DoubleEndedIterator<Item = (usize, &PopupModel<M, A>)> {
        visible_panes(&self.menus)
    }

    pub(crate) fn expanded_row(&self, level: usize) -> Option<usize> {
        if level + 1 < self.depth() { self.menus[level].highlight.index() } else { None }
    }

    pub fn depth(&self) -> usize {
        self.menus.len()
    }

    pub fn viewport(&self) -> Rect {
        self.last_viewport.unwrap_or(Rect::new(0.0, 0.0, 10_000.0, 10_000.0))
    }

    pub fn menu_bounds(&self) -> Option<Rect> { self.morph.map(|morph| morph.bounds).or_else(|| self.panes_bounds(&self.menus)) }


    fn panes_bounds(&self, menus: &[PopupModel<M, A>]) -> Option<Rect> {
        let viewport = self.viewport();
        let style = self.last_style.as_ref()?;
        let bounds = visible_panes(menus).map(|(level, pane)| {
            let at = pane.placement(viewport);
            PopoverSurface::new(at.rect, self.pane_pointer(level, pane, at), style).ink_bounds(style)
        }).reduce(Rect::union)?.intersect(viewport);
        let (x, y) = (bounds.x.floor(), bounds.y.floor());
        Some(Rect::new(x, y, bounds.max_x().ceil()-x, bounds.max_y().ceil()-y))
    }

    fn pane_pointer(&self, level: usize, pane: &PopupModel<M, A>, at: Placement) -> Option<PopupPointer> {
        if level != 0 && !pane.page { return None; }
        menu_pointer(at, pane.anchor_rect, self.last_style.as_ref()?)
    }

    pub fn opener(&self) -> Option<(MountId, Option<NodeId>)> {
        self.opener
    }

    pub fn highlighted_item(&self) -> Option<usize> {
        self.top_menu().and_then(|m| m.highlight.index())
    }

    fn set_highlighted_with_mode(&mut self, index: Option<usize>, keyboard_focus: bool) -> bool {
        let Some(top) = self.menus.last_mut() else { return false };
        let scrolled = keyboard_focus && index.is_some_and(|i| top.reveal(i));
        let next = MenuHighlight::active(index, keyboard_focus);
        if !scrolled && top.highlight == next {
            return false;
        }
        top.highlight = next;
        self.bump_content_rev();
        true
    }

    pub fn tooltip(&self) -> Option<&PopupModel<M, A>> {
        match &self.tooltip {
            TooltipPhase::Visible(model) => Some(model),
            TooltipPhase::Idle | TooltipPhase::Armed { .. } | TooltipPhase::Browsing { .. } => None,
        }
    }

    pub fn has_menu_tooltip(&self) -> bool {
        self.tooltip_from_menu
    }

    pub fn has_active_tooltip(&self) -> bool {
        matches!(self.tooltip, TooltipPhase::Armed { .. } | TooltipPhase::Visible(_))
    }

    pub fn next_timer_ns(&self) -> Option<u64> {
        let tip = match &self.tooltip {
            TooltipPhase::Armed { due_ns, .. } => Some(*due_ns),
            TooltipPhase::Browsing { until_ns } => Some(*until_ns),
            TooltipPhase::Idle | TooltipPhase::Visible(_) => None,
        };
        let hold = self.touch.as_ref()
            .filter(|touch| touch.target.is_some_and(|target| target.has_tooltip))
            .and_then(|touch| touch.hold_due_ns);
        match (tip, hold) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    pub fn open_menu_key(&self) -> Option<&M> {
        match self.menus.last().map(|p| &p.kind) {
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

    pub fn menu_surface_id(&self) -> u64 { self.menu_surface_id }

    fn reserve_menu_surface(&mut self) -> u64 {
        self.menu_surface_id = self.alloc_id();
        self.menu_surface_id
    }

    pub fn open_menu(
        &mut self,
        menu: M,
        title: String,
        sections: Vec<Vec<PopupItemSpec<A>>>,
        anchor: impl Into<PopupAnchor>,
        style: &MenuStyle,
        input_ns: u64,
    ) -> &PopupModel<M, A> {
        let anchor = anchor.into();
        let switched = self.menus.first().map(|root| (PopupMorph::placed(self.morph, 0, root.placement(self.viewport())).rect, self.menu_bounds()));
        self.entrance = PopupFade::enter(style.motion, self.reduced_motion, input_ns).filter(|_| switched.is_none());
        self.exit = None;
        self.morph = None;
        let id = if switched.is_some() { self.menu_surface_id } else { self.reserve_menu_surface() };
        self.tooltip = TooltipPhase::Idle;
        self.menu_tooltip = None;
        self.tooltip_from_menu = false;
        self.last_style = Some(*style);
        let mut model = PopupModel::from_sections(id, menu, title, sections, anchor.rect, style, input_ns);
        model.placement_side = anchor.side;
        if switched.is_some() { model.rows_id = self.alloc_id(); }
        model.fit_viewport(self.viewport());
        let initial = model
            .items
            .iter()
            .find(|i| i.is_interactive() && i.selected.is_some_and(crate::ChoiceIndicator::active))
            .map(|i| i.index);
        model.highlight = initial.map_or(MenuHighlight::None, MenuHighlight::Anchor);
        if let Some(index) = model.initial_reveal() { model.reveal(index); }
        self.touch = None;
        self.menus.clear();
        self.menus.push(model);
        self.prefer_pages = false;
        self.opener = None;
        if let Some((from, Some(old_bounds))) = switched.filter(|_| !self.reduced_motion)
            && let (Some(to), Some(bounds)) = (self.menus.first().map(|root| root.placed_rect(self.viewport())), self.panes_bounds(&self.menus)) {
            self.morph = PopupMorph::new(from, to, old_bounds.union(bounds), style.motion.switch, input_ns);
        }
        self.bump_content_rev();
        self.menus.last().unwrap()
    }

    pub fn refresh_menu(&mut self, sections: Option<Vec<Vec<PopupItemSpec<A>>>>, anchor: Option<PopupAnchor>, style: &MenuStyle) -> bool
    where M: Clone, A: Clone + PartialEq,
    {
        let Some(root) = self.root_menu() else { return false };
        let PopupKind::Menu { menu, title } = &root.kind else { return false };
        let current = PopupAnchor { rect: root.anchor_rect, side: root.placement_side };
        let anchor = anchor.map_or(current, |a| PopupAnchor { rect: normalize_anchor(a.rect), ..a });
        let sections = match sections {
            Some(sections) => sections,
            None if anchor == current && self.last_style.as_ref() == Some(style) => return false,
            None => root.items.chunk_by(|a, b| a.section == b.section)
                .map(|section| section.iter().map(|item| item.spec.clone()).collect()).collect(),
        };
        let mut fresh = PopupModel::from_sections(self.next_id, menu.clone(), title.clone(), sections,
            anchor.rect, style, root.opened_input_ns);
        fresh.placement_side = anchor.side;
        fresh.fit_viewport(self.viewport());
        if anchor == current && fresh.items == root.items && fresh.separator_ys == root.separator_ys
            && fresh.logical_size == root.logical_size && self.last_style.as_ref() == Some(style) {
            return false;
        }
        self.next_id += 1;
        self.last_style = Some(*style);
        let previous = std::mem::replace(&mut self.menus, vec![fresh]);
        let mut previous = previous.into_iter().peekable();
        while let Some(old) = previous.next() {
            let pane = self.menus.last_mut().unwrap();
            pane.id = old.id;
            if pane.items.len() == old.items.len() && pane.items.iter().zip(&old.items).all(|(a, b)|
                a.label == b.label && a.action == b.action && a.has_submenu == b.has_submenu && a.heading == b.heading) {
                pane.rows_id = old.rows_id;
            }
            pane.scroll_to(old.scroll_y);
            let mapped = old.highlight.index().and_then(|idx| {
                let before = old.items.get(idx)?;
                let matches = |row: &PopupItemLayout<A>| row.is_interactive() && row.label == before.label
                    && (row.action == before.action || (row.selected.is_some() && before.selected.is_some()));
                if pane.items.get(idx).is_some_and(matches) { return Some(idx); }
                let mut candidates = pane.items.iter().filter(|row| matches(row));
                let first = candidates.next()?.index;
                candidates.next().is_none().then_some(first)
            });
            pane.highlight = old.highlight.remap(mapped);
            if pane.highlight.keyboard() && let Some(i) = pane.highlight.index() { pane.reveal(i); }
            let Some((idx, next)) = pane.highlight.index().zip(previous.peek()) else { break };
            pane.reveal(idx);
            if !self.open_submenu_with_mode(idx, next.highlight.keyboard(), true) { break; }
        }
        self.follow_pointer();
        self.bump_content_rev();
        true
    }

    pub fn set_opener(&mut self, opener: Option<(MountId, Option<NodeId>)>) {
        self.opener = opener;
    }

    pub fn open_submenu(&mut self, item_index: usize, style: &MenuStyle, viewport: Rect, _: u64) -> bool
    where M: Clone, A: Clone,
    {
        self.last_style = Some(*style);
        self.last_viewport = Some(viewport);
        self.open_submenu_with_mode(item_index, true, true)
    }

    fn open_submenu_with_mode(&mut self, index: usize, keyboard: bool, allow_page: bool) -> bool
    where M: Clone, A: Clone,
    {
        let Some(parent) = self.top_menu() else { return false };
        let Some(item) = parent.items.get(index).filter(|i| i.is_interactive() && !i.submenu.is_empty()) else {
            return false;
        };
        let PopupKind::Menu { menu, title } = &parent.kind else { return false };
        if self.prefer_pages && !allow_page { return false; }
        let style = self.last_style.as_ref().unwrap();
        let viewport = self.viewport();
        let placed = parent.placed_rect(viewport);
        let row = Rect::new(placed.x, placed.y + item.rect.y - parent.scroll_y, placed.width, item.rect.height)
            .intersect(parent.row_viewport().translate(placed.x, placed.y));
        if row.is_empty() { return false; }
        let id = self.next_id;
        let mut child = PopupModel::from_sections(id, menu.clone(), item.label.clone(), item.submenu.clone(),
            row, style, parent.opened_input_ns);
        child.placement_side = if parent.placement_side == PlacementSide::Left {
            PlacementSide::Left
        } else { PlacementSide::Right };
        child.placement_gap = style.submenu_gap;
        child.placement_align = PlacementAlign::Start;
        child.fit_viewport(viewport);
        let placement = child.placement(viewport);
        let overlaps = self.visible_menus().any(|(_, m)| !placement.rect.intersect(m.placed_rect(viewport)).is_empty());
        if self.prefer_pages || overlaps {
            if !allow_page { return false; }
            let mut sections = item.submenu.clone();
            let mut back = PopupItemSpec::command(title.clone(), None);
            back.icon = Some(IconId::from_static(style.back_icon));
            sections.push(vec![back]);
            let root = self.root_menu().unwrap();
            child = PopupModel::from_sections(id, menu.clone(), item.label.clone(), sections,
                root.anchor_rect, style, root.opened_input_ns);
            child.fit_viewport(viewport);
            child.page = true;
        } else {
            child.placement_side = placement.side;
        }
        if self.tooltip_from_menu {
            self.close_tooltip();
        }
        self.next_id += 1;
        child.highlight = if keyboard { MenuHighlight::Keyboard(child.first_interactive()) } else { MenuHighlight::None };
        let parent = self.menus.last_mut().unwrap();
        parent.highlight = MenuHighlight::active(Some(index), keyboard);
        self.menus.push(child);
        self.bump_content_rev();
        true
    }

    fn menu_frame_transform(
        &self,
        menus: &[PopupModel<M, A>],
        fade: Option<PopupFade>,
        morph: Option<PopupMorph>,
    ) -> Option<(Rect, f32, [f32; 2], f32)> {
        let bounds = morph.map(|m| m.bounds).or_else(|| self.panes_bounds(menus))?;
        let (opacity, translation, scale) = match (fade, menus.first()) {
            (Some(fade), Some(root)) => {
                let (opacity, translation, [scale, _]) = fade.window_frame(root.anchor_rect, bounds);
                (opacity, translation, scale)
            }
            _ => (1.0, [0.0, 0.0], 1.0),
        };
        Some((bounds, opacity, translation, scale))
    }

    fn pane_frames(
        &self,
        menus: &[PopupModel<M, A>],
        fade: Option<PopupFade>,
        morph: Option<PopupMorph>,
    ) -> Option<(Rect, f32, Vec<MenuPaneFrame>)> {
        let (bounds, opacity, translation, scale) = self.menu_frame_transform(menus, fade, morph)?;
        let vp = self.viewport();
        let style = self.last_style.as_ref();
        let frames = visible_panes(menus).map(|(level, pane)| {
            let settled = pane.placement(vp);
            let at = PopupMorph::placed(morph, level, settled);
            let outline = style.map_or_else(
                || PopupOutline::rectangular(at.rect),
                |style| PopoverSurface::new(at.rect, self.pane_pointer(level, pane, at), style).outline,
            );
            MenuPaneFrame { level, placed: at.rect, outline, translation, scale }
        }).collect();
        Some((bounds, opacity, frames))
    }

    pub(crate) fn hit_pane(&self, world: [f32; 2]) -> Option<(usize, Option<usize>)> {
        let curve = self.corner_curve;
        let (_, _, frames) = self.pane_frames(&self.menus, self.entrance, self.morph)?;
        frames.into_iter().rev().find_map(|frame| {
            let pane = &self.menus[frame.level];
            frame.outline.transformed(frame.translation, frame.scale).contains(world, curve).then(|| {
                let inv = if frame.scale > 0.0 { 1.0 / frame.scale } else { 1.0 };
                let local = [
                    (world[0] - frame.translation[0]) * inv - frame.placed.x,
                    (world[1] - frame.translation[1]) * inv - frame.placed.y,
                ];
                (frame.level, pane.hit_item(local))
            })
        })
    }

    fn scroll_pane_to(&mut self, level: usize, offset: f32) -> bool {
        if !self.menus[level].scroll_to(offset) { return false; }
        let viewport = self.viewport();
        for child in level + 1..self.depth() {
            if self.menus[child].page { break; }
            let parent = &self.menus[child - 1];
            let placed = parent.placed_rect(viewport);
            let row = parent.items[parent.highlight.index().unwrap()].rect.translate(placed.x, placed.y - parent.scroll_y).intersect(parent.row_viewport().translate(placed.x, placed.y));
            if row.is_empty() { self.menus.truncate(child); break; }
            self.menus[child].anchor_rect = Rect::new(placed.x, row.y, placed.width, row.height);
        }
        if let Some(key) = self.menu_tooltip
            && self.menus[level].id == key.pane
            && self.menus[level].rows_id == key.rows_id
        {
            match self.menu_item_row_rect(level, key.row) {
                Some(row) => { self.reanchor_tooltip(row); }
                None => { self.close_tooltip(); }
            }
        }
        self.bump_content_rev();
        true
    }

    pub fn scroll_menu(&mut self, pos: [f32; 2], delta_y: f32) -> bool
    where M: Clone, A: Clone,
    {
        let Some((level, _)) = self.hit_pane(pos) else { return false };
        let scrolled = self.scroll_pane_to(level, self.menus[level].scroll_y + delta_y);
        scrolled | self.follow_pointer()
    }

    pub fn pointer_moved(&mut self, world: [f32; 2]) -> bool
    where M: Clone, A: Clone,
    {
        self.pointer = (!self.menus.is_empty()).then_some(world);
        self.hover_menu_item(self.hit_pane(world))
    }

    pub fn pointer_moved_at(&mut self, world: [f32; 2], tooltip_style: &TooltipStyle, now_ns: u64) -> bool
    where M: Clone, A: Clone,
    {
        self.pointer = (!self.menus.is_empty()).then_some(world);
        let hit = self.hit_pane(world);
        let hovered = self.hover_menu_item(hit);
        let tip = self.derive_menu_tooltip(hit, tooltip_style, now_ns);
        hovered | tip
    }

    fn menu_item_row_rect(&self, level: usize, idx: usize) -> Option<Rect> {
        let pane = self.menus.get(level)?;
        let item = pane.items.get(idx).filter(|item| item.is_interactive())?;
        let placed = pane.placed_rect(self.viewport());
        let row = Rect::new(placed.x, placed.y + item.rect.y - pane.scroll_y, placed.width, item.rect.height)
            .intersect(pane.row_viewport().translate(placed.x, placed.y));
        (!row.is_empty()).then_some(row)
    }

    fn menu_item_tooltip(&self, level: usize, idx: usize, style: &TooltipStyle) -> Option<(MenuTooltipKey, TooltipContent, Rect, PlacementSide, PlacementAlign)> {
        let pane = self.menus.get(level)?;
        let item = pane.items.get(idx).filter(|item| item.is_interactive())?;
        let content = item.tooltip.as_ref().filter(|tip| !tip.is_empty())?.clone();
        let row = self.menu_item_row_rect(level, idx)?;
        let viewport = self.viewport();
        let placed = pane.placed_rect(viewport);
        let tip_w = TooltipLayout::new(&content, style).size[0] as f32;
        let preferred = if pane.placement_side == PlacementSide::Left { PlacementSide::Left } else { PlacementSide::Right };
        let fits_right = placed.max_x() + TOOLTIP_ANCHOR_GAP + tip_w <= viewport.max_x();
        let fits_left = placed.x - TOOLTIP_ANCHOR_GAP - tip_w >= viewport.x;
        let (anchor, side, align) = if fits_right || fits_left {
            (row, preferred, PlacementAlign::Start)
        } else {
            (placed, PlacementSide::Top, PlacementAlign::Center)
        };
        let key = MenuTooltipKey { pane: pane.id, rows_id: pane.rows_id, row: idx };
        Some((key, content, anchor, side, align))
    }

    fn derive_menu_tooltip(&mut self, hit: Option<(usize, Option<usize>)>, style: &TooltipStyle, now_ns: u64) -> bool {
        let target = hit.and_then(|(level, idx)| self.menu_item_tooltip(level, idx?, style));
        let Some((key, content, anchor_rect, side, align)) = target else {
            self.menu_tooltip = None;
            if !self.tooltip_from_menu { return false; }
            if matches!(self.tooltip, TooltipPhase::Visible(_)) {
                self.tooltip = TooltipPhase::Browsing { until_ns: now_ns.saturating_add(TOOLTIP_DELAY_NS) };
                self.bump_content_rev();
                return true;
            }
            if !matches!(self.tooltip, TooltipPhase::Browsing { until_ns } if now_ns < until_ns) {
                self.tooltip = TooltipPhase::Idle;
                self.tooltip_from_menu = false;
            }
            return false;
        };
        let same_target = self.menu_tooltip == Some(key);
        self.menu_tooltip = Some(key);
        self.tooltip_from_menu = true;
        match &mut self.tooltip {
            TooltipPhase::Visible(_) => self.show_tooltip_at(content, anchor_rect, (side, align), style, now_ns, same_target),
            TooltipPhase::Browsing { until_ns } if now_ns < *until_ns =>
                self.show_tooltip_at(content, anchor_rect, (side, align), style, now_ns, false),
            TooltipPhase::Armed { content: armed, anchor_rect: anchor, side: armed_side, align: armed_align, .. } if same_target => {
                *armed = content;
                *anchor = anchor_rect;
                *armed_side = side;
                *armed_align = align;
                false
            }
            _ => {
                self.tooltip = TooltipPhase::Armed {
                    content, anchor_rect, side, align, due_ns: now_ns.saturating_add(TOOLTIP_DELAY_NS),
                };
                false
            }
        }
    }

    fn follow_pointer(&mut self) -> bool
    where M: Clone, A: Clone,
    {
        let pointer_last = self.menus.last().is_some_and(|top| !top.highlight.keyboard());
        match self.pointer.filter(|_| pointer_last) {
            Some(world) => self.hover_menu_item(self.hit_pane(world)),
            None => false,
        }
    }

    #[cfg(test)]
    pub fn touch_menu(&mut self, source: PointerSource, phase: PointerPhase, world: [f32; 2], device_ns: u64, now_ns: u64, policy: Policy) -> Option<MenuTouchAction> {
        self.touch_menu_with_palm(source, phase, world, [device_ns, now_ns], policy, crate::PalmTouch::NONE).map(|(action, _)| action)
    }

    pub fn touch_menu_with_palm(
        &mut self, source: PointerSource, phase: PointerPhase, world: [f32; 2],
        [device_ns, now_ns]: [u64; 2], policy: Policy, palm: crate::PalmTouch,
    ) -> Option<(MenuTouchAction, crate::PalmTouch)> {
        if self.menus.is_empty() { return None; }
        if phase == PointerPhase::Down {
            if self.tooltip_from_menu {
                self.close_tooltip();
            }
            if self.touch.is_none() {
                let target = self.hit_pane(world).map(|(level, row)| {
                    let pane = &self.menus[level];
                    let has_tooltip = row.and_then(|idx| pane.items.get(idx))
                        .is_some_and(|item| item.is_interactive() && item.tooltip.as_ref().is_some_and(|tip| !tip.is_empty()));
                    MenuTouchTarget { pane: pane.id, rows_id: pane.rows_id, row, start_scroll: pane.scroll_y, has_tooltip }
                });
                let mut contacts = Contacts::default();
                contacts.contact(0, Phase::Down, Some(world), device_ns, policy, true);
                let hold_due_ns = if target.is_some_and(|target| target.has_tooltip) {
                    Some(now_ns.saturating_add(policy.hold_ns()))
                } else {
                    contacts.decline_hold();
                    None
                };
                let down_palm = if source.is_touch() { palm } else { crate::PalmTouch::default() };
                self.touch = Some(MenuTouch { source, origin: world, policy, hold_due_ns, target, left: false, contacts, palm: down_palm });
            }
            return None;
        }
        if self.touch.as_ref()?.source != source { return None; }
        let mut touch = self.touch.take()?;
        if matches!(phase, PointerPhase::Cancel | PointerPhase::Leave) { return None; }
        let pane = match touch.target {
            Some(target) => {
                let (level, _) = self.visible_menus().find(|(_, p)| p.id == target.pane && p.rows_id == target.rows_id)?;
                Some((level, target))
            }
            None => None,
        };
        let phase = if phase == PointerPhase::Move { Phase::Move } else { Phase::Up };
        let slop = touch.policy.slop;
        let can_scroll = pane.is_some_and(|(level, _)| self.menus[level].natural_size[1] > self.menus[level].logical_size[1]);
        let scrolling = can_scroll && (touch.contacts.decided() == Some(Intent::Drag(Axis::Vertical)) || (world[1] - touch.origin[1]).abs() >= slop);
        let in_bounds = match pane {
            Some((_, t)) => t.row.and_then(|r| self.presented_menu_row_rect(t.pane, t.rows_id, r))
                .is_some_and(|rect| crate::component::point_in_expanded_rect(rect, world, slop)),
            None => self.hit_pane(world).is_none() && Axis::motion(touch.origin, world, slop).is_none(),
        };
        if !in_bounds { touch.left = true; }
        let control = if scrolling {
            if phase == Phase::Move { ControlMotion::Drag(Axis::Vertical) } else { ControlMotion::Left }
        } else if touch.left { ControlMotion::Left } else { ControlMotion::Eligible };
        let decision = touch.contacts.contact_control(0, phase, Some(world), device_ns, touch.policy, control);
        if touch.contacts.repeat_deadline().is_none() {
            touch.hold_due_ns = None;
        }
        if touch.contacts.decided() == Some(Intent::Drag(Axis::Vertical)) && let Some((level, target)) = pane {
            self.scroll_pane_to(level, target.start_scroll + touch.origin[1] - world[1]);
        }
        if phase == Phase::Move {
            self.touch = Some(touch);
        } else if decision == Some(Intent::Tap(1)) {
            let resolved = crate::PalmTouch {
                controls_ignored: touch.palm.controls_ignored || (source.is_touch() && palm.controls_ignored),
                ..crate::PalmTouch::NONE
            };
            return match pane {
                Some((level, target)) => target.row.map(|row| (MenuTouchAction::Activate { level, row }, resolved)),
                None => Some((MenuTouchAction::Dismiss, resolved)),
            };
        }
        None
    }

    pub(crate) fn hover_menu_item(&mut self, hit: Option<(usize, Option<usize>)>) -> bool
    where M: Clone, A: Clone,
    {
        let Some((level, idx)) = hit else { return self.set_highlighted_with_mode(None, false) };
        if level + 1 < self.depth() && (idx.is_none() || self.menus[level].highlight.index() == idx) {
            return false;
        }
        let previous = self.content_rev;
        self.close_to_depth(level + 1);
        if self.set_highlighted_with_mode(idx, false) && let Some(index) = idx {
            self.open_submenu_with_mode(index, false, false);
        }
        self.content_rev != previous
    }

    fn focus_item(&mut self, level: usize, index: usize) -> bool {
        let is_valid = self.menus.get(level).and_then(|m| m.items.get(index)).is_some_and(|i| i.is_interactive());
        if !is_valid { return false; }
        let closed = self.close_to_depth(level + 1);
        self.set_highlighted_with_mode(Some(index), true) || closed
    }

    fn is_back_item(&self, index: usize) -> bool {
        self.top_menu().is_some_and(|m| m.page && m.items.last().is_some_and(|back| back.index == index))
    }

    pub fn close_submenu(&mut self) -> bool {
        self.close_to_depth(self.depth().saturating_sub(1))
    }

    pub fn close_to_depth(&mut self, depth: usize) -> bool {
        let depth = depth.max(1);
        if self.depth() <= depth { return false; }
        self.menus.truncate(depth);
        if self.tooltip_from_menu {
            self.close_tooltip();
        }
        self.bump_content_rev();
        true
    }

    pub fn reanchor_tooltip(&mut self, anchor_rect: Rect) -> bool {
        match &mut self.tooltip {
            TooltipPhase::Armed { anchor_rect: anchor, .. } => { *anchor = anchor_rect; false }
            TooltipPhase::Visible(tip) if tip.anchor_rect != normalize_anchor(anchor_rect) => {
                tip.anchor_rect = normalize_anchor(anchor_rect);
                self.bump_content_rev();
                true
            }
            _ => false,
        }
    }

    pub fn derive_tooltip(
        &mut self, target: Option<(TooltipContent, Rect)>, same_target: bool, style: &TooltipStyle, now_ns: u64,
    ) -> bool {
        if !self.menus.is_empty() {
            return if self.tooltip_from_menu { false } else { self.close_tooltip() };
        }
        self.menu_tooltip = None;
        self.tooltip_from_menu = false;
        let Some((content, anchor_rect)) = target else {
            if matches!(self.tooltip, TooltipPhase::Visible(_)) {
                self.tooltip = TooltipPhase::Browsing { until_ns: now_ns.saturating_add(TOOLTIP_DELAY_NS) };
                self.bump_content_rev();
                return true;
            }
            if !matches!(self.tooltip, TooltipPhase::Browsing { until_ns } if now_ns < until_ns) {
                self.tooltip = TooltipPhase::Idle;
            }
            return false;
        };
        match &mut self.tooltip {
            TooltipPhase::Visible(_) => self.show_tooltip_at(content, anchor_rect, (PlacementSide::Bottom, PlacementAlign::Center), style, now_ns, same_target),
            TooltipPhase::Browsing { until_ns } if now_ns < *until_ns =>
                self.show_tooltip_at(content, anchor_rect, (PlacementSide::Bottom, PlacementAlign::Center), style, now_ns, false),
            TooltipPhase::Armed { content: armed, anchor_rect: anchor, .. } if same_target => {
                *armed = content;
                *anchor = anchor_rect;
                false
            }
            _ => {
                self.tooltip = TooltipPhase::Armed {
                    content, anchor_rect, side: PlacementSide::Bottom, align: PlacementAlign::Center,
                    due_ns: now_ns.saturating_add(TOOLTIP_DELAY_NS),
                };
                false
            }
        }
    }

    pub fn tick_tooltip(&mut self, now_ns: u64, style: &TooltipStyle) -> bool {
        let held_tip = self.touch.as_mut()
            .filter(|touch| !touch.left && touch.target.is_some_and(|target| target.has_tooltip)
                && touch.hold_due_ns.is_some_and(|due| now_ns >= due))
            .and_then(|touch| {
                touch.hold_due_ns = None;
                let due_device = touch.contacts.repeat_deadline()?;
                (touch.contacts.advance(due_device) == Some(Intent::Hold)).then_some(touch.target?)
            })
            .and_then(|target| {
                let row = target.row?;
                let _ = self.presented_menu_row_rect(target.pane, target.rows_id, row)?;
                let level = self.visible_menus().find(|(_, pane)| pane.id == target.pane && pane.rows_id == target.rows_id).map(|(level, _)| level)?;
                let tip = self.menu_item_tooltip(level, row, style)?;
                Some((row, tip))
            });
        if let Some((row, (key, content, anchor_rect, side, align))) = held_tip {
            let _ = self.set_highlighted_with_mode(Some(row), false);
            self.menu_tooltip = Some(key);
            self.tooltip_from_menu = true;
            self.hint = PopupFade::hint(style.motion, self.reduced_motion, now_ns);
            return self.show_tooltip_at(content, anchor_rect, (side, align), style, now_ns, false);
        }
        if !self.menus.is_empty() && !self.tooltip_from_menu { return self.close_tooltip(); }
        if matches!(&self.tooltip, TooltipPhase::Browsing { until_ns } if now_ns >= *until_ns) {
            self.tooltip = TooltipPhase::Idle;
            self.menu_tooltip = None;
            self.tooltip_from_menu = false;
            return false;
        }
        if !matches!(&self.tooltip, TooltipPhase::Armed { due_ns, .. } if now_ns >= *due_ns) {
            return false;
        }
        let TooltipPhase::Armed { content, anchor_rect, side, align, .. } =
            std::mem::replace(&mut self.tooltip, TooltipPhase::Idle) else { return false };
        self.hint = PopupFade::hint(style.motion, self.reduced_motion, now_ns);
        self.show_tooltip_at(content, anchor_rect, (side, align), style, now_ns, false)
    }

    fn show_tooltip_at(
        &mut self, content: TooltipContent, anchor_rect: Rect, (side, align): (PlacementSide, PlacementAlign),
        style: &TooltipStyle, input_ns: u64, same_target: bool,
    ) -> bool {
        let anchor_rect = normalize_anchor(anchor_rect);
        let (id, opened_ns) = if let TooltipPhase::Visible(tip) = &mut self.tooltip {
            if matches!(&tip.kind, PopupKind::Tooltip(shown) if *shown == content) {
                if tip.anchor_rect == anchor_rect && tip.placement_side == side && tip.placement_align == align { return false; }
                tip.anchor_rect = anchor_rect;
                tip.placement_side = side;
                tip.placement_align = align;
                if !same_target { tip.opened_input_ns = input_ns; }
                self.bump_content_rev();
                return true;
            }
            (tip.id, if same_target { tip.opened_input_ns } else { input_ns })
        } else { (self.alloc_id(), input_ns) };
        self.tooltip = TooltipPhase::Visible(PopupModel::tooltip_at(id, content, anchor_rect, side, align, style, opened_ns));
        self.bump_content_rev();
        true
    }

    pub fn open_tooltip(&mut self, content: TooltipContent, anchor_rect: Rect, style: &TooltipStyle, input_ns: u64) -> bool {
        if !self.menus.is_empty() { return false; }
        self.menu_tooltip = None;
        self.tooltip_from_menu = false;
        self.show_tooltip_at(content, anchor_rect, (PlacementSide::Bottom, PlacementAlign::Center), style, input_ns, true)
    }

    pub fn close_menu(&mut self) -> bool {
        if self.menus.is_empty() { return false; }
        if self.tooltip_from_menu {
            self.close_tooltip();
        }
        let menus = std::mem::take(&mut self.menus);
        self.exit = self.last_style.and_then(|style| PopupFade::exit(style.motion, self.reduced_motion, self.entrance))
            .map(|fade| PopupExit { menus, fade });
        self.touch = None;
        self.pointer = None;
        self.opener = None;
        self.entrance = None;
        self.morph = None;
        self.bump_content_rev();
        true
    }

    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced { (self.entrance, self.morph, self.exit, self.hint) = (None, None, None, None); }
    }

    pub fn step_motion(&mut self, now_ns: u64) -> bool {
        let settled = |fade: &mut PopupFade| !fade.step(now_ns);
        if self.entrance.as_mut().is_some_and(settled) { self.entrance = None; }
        if self.hint.as_mut().is_some_and(settled) { self.hint = None; }
        if self.exit.as_mut().is_some_and(|exit| settled(&mut exit.fade)) { self.exit = None; }
        if let Some(morph) = self.morph.as_mut() {
            morph.now_ns = morph.now_ns.max(now_ns);
            if !morph.settle.settling(morph.now_ns) { self.morph = None; }
            self.bump_content_rev();
        }
        self.is_animating()
    }

    pub fn is_animating(&self) -> bool { self.entrance.is_some() || self.morph.is_some() || self.exit.is_some() || self.hint.is_some() }

    pub fn menu_generation(&self) -> Option<u64> {
        (!self.menus.is_empty()).then_some(self.menu_surface_id)
    }

    pub fn menu_surface_entry(&self, parent: Option<ctk_scene::SurfaceId>) -> Option<ctk_scene::SurfaceEntry> {
        let id = ctk_scene::SurfaceId::menu(self.menu_generation()?);
        Some(ctk_scene::SurfaceEntry { id, parent, preset: ctk_scene::SurfacePreset::POPUP_MENU, steered_by: ctk_scene::SteerKeys::EMPTY })
    }

    pub fn menu_matches(&self, generation: u64, rows_id: Option<u64>, pos: Option<[f32; 2]>) -> bool {
        if self.menu_generation() != Some(generation) { return false; }
        let Some(rows_id) = rows_id else { return true };
        match pos {
            Some(pos) => self.hit_pane(pos).is_some_and(|(level, _)| self.menus[level].rows_id == rows_id),
            None => self.visible_menus().any(|(_, pane)| pane.rows_id == rows_id),
        }
    }

    pub fn menu_matches_row(&self, generation: u64, rows_id: u64, row: Option<usize>, pos: [f32; 2]) -> bool {
        if self.menu_generation() != Some(generation) { return false; }
        self.hit_pane(pos).is_some_and(|(level, live_row)| self.menus[level].rows_id == rows_id && live_row == row)
    }

    pub fn menu_matches_touch(&self, generation: u64, rows_id: u64, phase: PointerPhase, row: Option<usize>, pos: [f32; 2]) -> bool {
        if phase == PointerPhase::Down {
            self.menu_matches_row(generation, rows_id, row, pos)
        } else {
            self.menu_generation() == Some(generation)
        }
    }

    fn presented_row_rect(&self, frame: &MenuPaneFrame, idx: usize) -> Option<Rect> {
        let pane = self.menus.get(frame.level)?;
        let item = pane.items.get(idx).filter(|item| item.is_interactive())?;
        let row = item.rect.translate(frame.placed.x, frame.placed.y - pane.scroll_y).intersect(pane.row_clip(frame.placed));
        (!row.is_empty()).then(|| row.scale(frame.scale).translate(frame.translation[0], frame.translation[1]))
    }

    fn presented_menu_row_rect(&self, pane_id: u64, rows_id: u64, idx: usize) -> Option<Rect> {
        let (_, _, frames) = self.pane_frames(&self.menus, self.entrance, self.morph)?;
        let frame = frames.into_iter().find(|f| self.menus[f.level].id == pane_id && self.menus[f.level].rows_id == rows_id)?;
        self.presented_row_rect(&frame, idx)
    }

    pub fn presented_menu(&self) -> Option<ctk_scene::PresentedMenu> {
        if self.menus.is_empty() { return None; }
        self.last_style.as_ref()?;
        let (_, _, frames) = self.pane_frames(&self.menus, self.entrance, self.morph)?;
        let panes: Vec<ctk_scene::PresentedMenuPane> = frames.into_iter().map(|frame| {
            let pane = &self.menus[frame.level];
            let rows: Arc<[(usize, Rect)]> = pane.items.iter().filter_map(|item| {
                self.presented_row_rect(&frame, item.index).map(|row| (item.index, row))
            }).collect();
            ctk_scene::PresentedMenuPane {
                id: pane.id,
                rows_id: pane.rows_id,
                outline: frame.outline.transformed(frame.translation, frame.scale),
                rows,
            }
        }).collect();
        (!panes.is_empty()).then(|| ctk_scene::PresentedMenu {
            generation: self.menu_surface_id,
            panes: panes.into(),
        })
    }

    pub(crate) fn opener_node(&self) -> Option<NodeId> {
        self.opener.filter(|_| !self.menus.is_empty()).and_then(|(_, node)| node)
    }

    pub(crate) fn sibling_step(&self, keysym: u32) -> Option<bool> {
        let [root] = self.menus.as_slice() else { return None };
        match keysym {
            KEYSYM_LEFT => Some(false),
            KEYSYM_RIGHT => root.highlight.index().and_then(|i| root.items.get(i))
                .is_none_or(|item| !item.is_interactive() || item.submenu.is_empty()).then_some(true),
            _ => None,
        }
    }

    pub fn close_tooltip(&mut self) -> bool {
        let was_visible = matches!(self.tooltip, TooltipPhase::Visible(_));
        self.tooltip = TooltipPhase::Idle;
        self.menu_tooltip = None;
        self.tooltip_from_menu = false;
        self.hint = None;
        if was_visible {
            self.bump_content_rev();
        }
        was_visible
    }

    pub fn dismiss_top(&mut self) -> (bool, bool) {
        if self.depth() > 1 {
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

    pub fn fill_pictures(&mut self, texture: impl Fn(u64) -> Option<u64>) {
        for picture in self.menus.iter_mut().flat_map(|menu| &mut menu.items).filter_map(|item| item.spec.picture.as_mut()) {
            picture.texture = texture(picture.key).or(picture.texture);
        }
    }

    fn move_beside(&mut self, current: Option<usize>, forward: bool) -> MenuKeyOutcome<A> {
        let next = self.menus.last().and_then(|menu| menu.beside(current, forward));
        if next.is_some() { self.set_highlighted_with_mode(next, true); }
        MenuKeyOutcome::Moved(next.or(current))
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
        self.last_style = Some(*style);
        self.last_viewport = Some(viewport);
        if self.tooltip_from_menu && !matches!(key.keysym, KEYSYM_RETURN | KEYSYM_KP_ENTER | KEYSYM_SPACE) {
            self.close_tooltip();
        }
        let Some(top) = self.menus.last() else {
            return MenuKeyOutcome::Ignored;
        };
        let cur = top.highlight.index();
        match key.keysym {
            KEYSYM_DOWN => {
                let next = top.step_interactive(cur, true);
                self.set_highlighted_with_mode(next, true);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_UP => {
                let next = top.step_interactive(cur, false);
                self.set_highlighted_with_mode(next, true);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_PAGE_UP | KEYSYM_PAGE_DOWN => {
                let start = cur.and_then(|i| top.items.get(i)).map_or(top.scroll_y, |row| row.rect.y);
                let page = top.logical_size[1] as f32;
                let next = if key.keysym == KEYSYM_PAGE_DOWN {
                    top.items.iter().find(|i| i.is_interactive() && i.rect.y >= start + page)
                        .map(|i| i.index).or_else(|| top.last_interactive())
                } else {
                    top.items.iter().rev().find(|i| i.is_interactive() && i.rect.y <= start - page)
                        .map(|i| i.index).or_else(|| top.first_interactive())
                };
                self.set_highlighted_with_mode(next, true);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_HOME => {
                let next = top.first_interactive();
                self.set_highlighted_with_mode(next, true);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_END => {
                let next = top.last_interactive();
                self.set_highlighted_with_mode(next, true);
                MenuKeyOutcome::Moved(next)
            }
            KEYSYM_RIGHT => {
                if let Some(idx) = cur
                    && self.open_submenu(idx, style, viewport, now_ns)
                {
                    MenuKeyOutcome::OpenedSubmenu
                } else {
                    self.move_beside(cur, true)
                }
            }
            KEYSYM_LEFT => {
                if self.close_submenu() {
                    MenuKeyOutcome::ClosedSubmenu
                } else {
                    self.move_beside(cur, false)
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
                if self.is_back_item(idx) {
                    self.close_submenu();
                    return MenuKeyOutcome::ClosedSubmenu;
                }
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
        M: Clone,
        A: Clone,
    {
        if self.is_back_item(index) {
            self.close_submenu();
            return Update::consumed().with_rebuild();
        }
        let Some(top) = self.menus.last() else {
            return Update::ignored();
        };
        let Some(item) = top.items.get(index).filter(|i| i.is_interactive()) else {
            return Update::ignored();
        };
        if !item.submenu.is_empty() && item.action.is_none() {
            if self.open_submenu_with_mode(index, false, true) {
                return Update::consumed().with_rebuild();
            }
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

    pub fn menu_takes_input(&self) -> bool {
        !self.menus.is_empty()
    }

    pub fn surface_spec(&self, slot: crate::PopupSlot, scale: f32, theme_revision: impl FnOnce() -> u64) -> Option<crate::PopupSurfaceSpec> {
        let crate::PopupSlot::Tooltip = slot;
        let tip = self.tooltip()?;
        let bounds = tip.placed_rect(self.viewport());
        Some(crate::PopupSurfaceSpec {
            id: tip.id, anchor_rect: tip.anchor_rect, opened_input_ns: tip.opened_input_ns,
            placed_origin: Some([bounds.x, bounds.y]),
            logical_size: [bounds.width.ceil() as u32, bounds.height.ceil() as u32],
            grab: tip.grab, scale_bits: scale.to_bits(),
            content_rev: crate::hash_key((self.content_rev(), theme_revision(), self.hint.map(|fade| fade.revision()))),
        })
    }

    pub fn surface_scene<C: Copy, Th>(&self, slot: crate::PopupSlot, _class: C, scale: f32, theme: &Th) -> Option<SceneTransaction>
    where Th: MenuCatalog<Class = C> + crate::style::ScrollbarCatalog + crate::style::TooltipCatalog {
        let crate::PopupSlot::Tooltip = slot;
        let tip = self.tooltip()?;
        let mut scene = super::TooltipPopup { class: Default::default(), popup: tip, scale }.scene(theme, self.corner_curve);
        if let Some(fade) = self.hint { fade.apply(&mut scene, tip.anchor_rect, tip.placed_rect(self.viewport())); }
        Some(scene)
    }

    pub fn paint_menus_in_window<C: Copy, Th, T, O>(
        &self,
        target: &mut crate::retained::SubtreeSpliceTarget<'_, T, O>,
        viewport: [f32; 2],
        scale: f32,
        class: C,
        theme: &Th,
        content_block: (O, T),
    ) -> Option<(Rect, u64)>
    where
        Th: MenuCatalog<Class = C> + crate::style::ScrollbarCatalog,
        T: Clone, O: Clone,
    {
        let (menus, fade, morph) = if !self.menus.is_empty() {
            (&self.menus, self.entrance, self.morph)
        } else if let Some(exit) = &self.exit {
            (&exit.menus, Some(exit.fade), None)
        } else {
            return None;
        };
        let style = self.last_style.as_ref()?;
        let (bounds, opacity, frames) = self.pane_frames(menus, fade, morph)?;
        if self.menus.is_empty() && opacity <= 0.0 { return None; }
        if self.menus.is_empty() {
            for frame in &frames {
                target.hits.block_content(frame.outline.transformed(frame.translation, frame.scale).bounds(), content_block.0.clone(), content_block.1.clone());
            }
        }
        let (transform, effect) = match (fade, frames.first()) {
            (Some(_), Some(first)) => {
                let tx = target.transforms.push(Some(ctk_scene::TransformId::ROOT), first.translation, [first.scale, first.scale]);
                let ef = target.effects.push(Some(ctk_scene::EffectId::ROOT), opacity);
                (tx, ef)
            }
            _ => (ctk_scene::TransformId::ROOT, ctk_scene::EffectId::ROOT),
        };
        let mut builder: crate::retained::SubtreeBuilder<(), ()> = crate::retained::SubtreeBuilder::new(
            viewport, scale.max(0.5), false, crate::interaction::InteractionSnapshot::empty(), self.corner_curve,
        );
        {
            let mut ctx = crate::paint::PaintCtx::from_builder(&mut builder);
            ctx.with_transform(transform, |ctx| {
                ctx.with_effect(effect, |ctx| {
                    for frame in &frames {
                        let popup = &menus[frame.level];
                        let pane = frame.outline.rect;
                        MenuPopup { class, popup, scale }.paint_pane(
                            ctx, theme, &PopoverSurface { outline: frame.outline }, style,
                            frame.level + 1 == menus.len() && popup.keyboard_focus(),
                        );
                        if popup.natural_size[1] > popup.logical_size[1] {
                            ctx.with_shaped_clip(pane, frame.outline.radii(), frame.outline.shape, |ctx| crate::Scrollbar {
                                class: Default::default(), viewport: pane, content_height: popup.natural_size[1] as f32,
                                offset_y: popup.scroll_y, state: crate::Interaction::NONE,
                            }.paint(ctx, theme, crate::widget::ScrollbarPresentation::Always));
                        }
                    }
                });
            });
        }
        let start = target.list.commands.len();
        let clip_off = target.clips.splice(builder.clips.nodes());
        for mut cmd in builder.list.commands {
            let (_, clip, _) = cmd.properties_mut();
            *clip = clip.map(|id| clip_off.rebase(id));
            target.list.push(cmd);
        }
        let end = target.list.commands.len();
        let revision = crate::hash_key((
            self.menu_surface_id,
            self.content_rev,
            fade.as_ref().map(PopupFade::revision),
            morph.map(|m| m.now_ns),
        ));
        if end > start {
            target.list.layers.push(ctk_scene::RetainedLayer {
                id: crate::hash_key("popup-menu-cascade"),
                revision,
                start,
                end,
                transform,
                clip: None,
                effect,
                reserved_elevated: true,
            });
        }
        Some((bounds, revision))
    }

    pub fn menu_scene<C: Copy, Th>(&self, class: C, scale: f32, theme: &Th) -> Option<SceneTransaction>
    where
        Th: MenuCatalog<Class = C> + crate::style::ScrollbarCatalog,
    {
        let vp = [self.viewport().max_x().max(1.0), self.viewport().max_y().max(1.0)];
        let mut assembly = crate::SceneAssembly::<(), ()>::new(ctk_scene::TransformTree::new(), vp, scale, 0.0, self.corner_curve);
        self.paint_menus_in_window(&mut assembly.splice_target(), vp, scale, class, theme, ((), ()))?;
        let (mut scene, _) = assembly.finalize(vp, 0, true, 0, &mut crate::PodDamageTracker::default(), &mut crate::CompositorMotionState::default());
        scene.hit_regions.4 = self.presented_menu();
        if let Some(entry) = self.menu_surface_entry(None) {
            scene.hit_regions = scene.hit_regions.with_surfaces(Arc::from([entry]), 0.0);
        }
        Some(scene)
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
    fn item_node(self, popup_id: u64, index: usize) -> NodeId {
        crate::a11y::keyed_node(self.item_base, (popup_id, index))
    }

    fn item_index<M, A>(self, popup: &PopupModel<M, A>, node: NodeId) -> Option<usize> {
        popup.items.iter().position(|item| self.item_node(popup.rows_id, item.index) == node)
    }

    fn pane_node(self, popup_id: u64) -> NodeId {
        crate::a11y::keyed_node(self.menu.0, popup_id)
    }

    fn menu_level<M, A>(self, stack: &PopupStack<M, A>, node: NodeId) -> Option<usize> {
        stack.visible_menus().find_map(|(level, pane)| {
            let id = self.pane_node(pane.id);
            (id == node).then_some(level)
        })
    }

    fn visible_item<M, A>(self, stack: &PopupStack<M, A>, node: NodeId) -> Option<(usize, usize)> {
        stack.visible_menus().find_map(|(level, popup)| self.item_index(popup, node).map(|i| (level, i)))
    }

    pub fn contains_node<M, A>(self, stack: &PopupStack<M, A>, node: NodeId) -> bool {
        self.menu_level(stack, node).is_some() || self.visible_item(stack, node).is_some()
    }

    pub fn handle_action<M: Clone, A: Clone, Msg>(
        self, stack: &mut PopupStack<M, A>, node: NodeId, action: Action, map_action: impl FnOnce(A) -> Msg,
    ) -> Option<Update<Msg>> {
        if let Some(level) = self.menu_level(stack, node) {
            match action {
                Action::ScrollDown | Action::ScrollUp => {
                    let pane = &stack.menus[level];
                    let distance = pane.logical_size[1] as f32 * if action == Action::ScrollDown { 1.0 } else { -1.0 };
                    stack.scroll_pane_to(level, pane.scroll_y + distance);
                }
                _ => return None,
            }
            return Some(Update::consumed().with_rebuild());
        }
        let (level, index) = self.visible_item(stack, node)?;
        let expanded = stack.expanded_row(level) == Some(index);
        let item = &stack.menus[level].items[index];
        if action == Action::ScrollIntoView {
            if stack.menus[level].reveal(index) {
                stack.close_to_depth(level + 1);
                stack.bump_content_rev();
            }
            return Some(Update::consumed().with_rebuild());
        }
        if !item.is_interactive() { return Some(Update::ignored()); }
        match action {
            Action::Focus => { stack.focus_item(level, index); }
            Action::Collapse if expanded => { stack.close_to_depth(level + 1); }
            Action::Expand if item.has_submenu => {
                if !expanded {
                    stack.focus_item(level, index);
                    stack.open_submenu_with_mode(index, true, true);
                }
            }
            Action::Click => {
                if !expanded {
                    stack.focus_item(level, index);
                    return Some(stack.activate_menu_item(index, map_action));
                }
            }
            _ => return None,
        }
        Some(Update::consumed().with_rebuild())
    }

    fn emit_menu_items<M,A>(
        self, popup: &PopupModel<M,A>, frame: &MenuPaneFrame,
        open_row: Option<usize>,
        item_author_id: &impl Fn(&PopupItemLayout<A>) -> String,
        tree: &mut TreeBuilder<()>,
    ) -> Vec<NodeId> {
        let view = popup.row_clip(frame.placed);
        let mut item_ids = Vec::with_capacity(popup.items.len());
        for item in &popup.items {
            let iid = self.item_node(popup.rows_id, item.index);
            let role = match item.selected {
                _ if item.heading => Role::Heading,
                Some(ChoiceIndicator::Check(_)) => Role::MenuItemCheckBox,
                Some(ChoiceIndicator::Radio(_)) => Role::MenuItemRadio,
                None => Role::MenuItem,
            };
            let mut node = Node::new(role);
            node.set_author_id(item_author_id(item));
            node.set_label(item.label.as_str());
            if let Some(text) = item.detail.as_ref().or(item.icon_mark.as_ref()) { node.set_description(text.as_str()); }
            let bounds = item.rect.translate(frame.placed.x, frame.placed.y - popup.scroll_y).intersect(view);
            if !bounds.is_empty() {
                node.set_bounds(ak_rect(bounds.scale(frame.scale).translate(frame.translation[0], frame.translation[1])));
            }
            if !item.heading {
                set_click_enabled(&mut node, item.enabled);
                node.add_action(Action::ScrollIntoView);
                if let Some(shortcut) = &item.shortcut {
                    node.set_keyboard_shortcut(shortcut.as_str());
                }
                if let Some(sel) = item.selected {
                    node.set_toggled(toggled(sel.active()));
                }
                if item.has_submenu {
                    node.set_has_popup(HasPopup::Menu);
                    node.set_expanded(open_row == Some(item.index));
                    if item.enabled {
                        node.add_action(Action::Expand);
                        if open_row == Some(item.index) {
                            node.add_action(Action::Collapse);
                        }
                    }
                }
            }
            if tree.push_node(iid, node) {
                item_ids.push(iid);
            }
        }
        item_ids
    }

    pub fn menu_tree<M, A>(
        self, stack: &PopupStack<M, A>, focus: NodeId,
        item_author_id: impl Fn(&PopupItemLayout<A>) -> String,
    ) -> Option<accesskit::TreeUpdate> {
        stack.top_menu()?;
        let (_, _, frames) = stack.pane_frames(&stack.menus, stack.entrance, stack.morph)?;
        let mut tree = TreeBuilder::<()>::new(self.root, focus);
        for frame in frames {
            let popup = &stack.menus[frame.level];
            let is_top = frame.level + 1 == stack.depth();
            let open_row = if is_top { None } else { popup.highlight.index() };
            let item_ids = self.emit_menu_items(popup, &frame, open_row, &item_author_id, &mut tree);
            let PopupKind::Menu { title, .. } = &popup.kind else { continue };
            let mut menu = Node::new(Role::Menu);
            menu.set_label(title.as_str());
            menu.set_bounds(ak_rect(frame.placed.scale(frame.scale).translate(frame.translation[0], frame.translation[1])));
            menu.set_clips_children();
            if popup.natural_size[1] > popup.logical_size[1] {
                menu.set_scroll_y(f64::from(popup.scroll_y));
                menu.set_scroll_y_min(0.0);
                menu.set_scroll_y_max((popup.natural_size[1] - popup.logical_size[1]) as f64);
                menu.add_action(Action::ScrollUp);
                menu.add_action(Action::ScrollDown);
            }
            menu.set_children(item_ids);
            let id = self.pane_node(popup.id);
            tree.push_child(self.root, id, menu);
            if is_top {
                tree.request_focus(FocusPriority::POPUP, popup.highlight.index().map_or(id, |i| self.item_node(popup.rows_id, i)));
            }
        }
        Some(tree.finish_update(Node::new(Role::Window)))
    }

    pub fn tooltip_tree<M, A>(self, stack: &PopupStack<M, A>, focus: NodeId) -> Option<accesskit::TreeUpdate> {
        let tip = stack.tooltip()?;
        let PopupKind::Tooltip(content) = &tip.kind else { return None };
        let mut tree = TreeBuilder::<()>::new(self.root, focus);
        let mut tooltip = Node::new(Role::Tooltip);
        tooltip.set_label(content.plain());
        tooltip.set_bounds(ak_rect(tip.placed_rect(stack.viewport())));
        tree.push_child(self.root, self.tooltip, tooltip);
        Some(tree.finish_update(Node::new(Role::Window)))
    }

    pub fn tree<M, A>(
        self, stack: &PopupStack<M, A>, focus: NodeId,
        item_author_id: impl Fn(&PopupItemLayout<A>) -> String,
    ) -> Option<accesskit::TreeUpdate> {
        match (self.menu_tree(stack, focus, item_author_id), self.tooltip_tree(stack, focus)) {
            (Some(mut menu), Some(tip)) => { self.attach(&mut menu, &tip); Some(menu) }
            (Some(menu), None) => Some(menu),
            (None, tip) => tip,
        }
    }

    pub fn attach(self, frame: &mut accesskit::TreeUpdate, popup: &accesskit::TreeUpdate) {
        let root_index = frame.nodes.iter().position(|(id, _)| *id == self.root);
        let popup_root = popup.nodes.iter().find(|(id, _)| *id == self.root);
        if let (Some(index), Some((_, new_root))) = (root_index, popup_root) {
            let mut children = frame.nodes[index].1.children().to_vec();
            let before_dialog = frame.nodes.iter()
                .filter(|(_, node)| matches!(node.role(), Role::Dialog | Role::AlertDialog))
                .filter_map(|(id, _)| children.iter().position(|child| child == id))
                .min().unwrap_or(children.len());
            children.splice(before_dialog..before_dialog, new_root.children().iter().copied());
            frame.nodes[index].1.set_children(children);
        }
        for (id, node) in &popup.nodes {
            if *id != self.root {
                frame.nodes.push((*id, node.clone()));
                if *id == popup.focus { frame.focus = *id; }
            }
        }
    }
}

fn visible_panes<M, A>(menus: &[PopupModel<M, A>]) -> impl DoubleEndedIterator<Item = (usize, &PopupModel<M, A>)> {
    let first = menus.iter().rposition(|m| m.page).unwrap_or(0);
    menus.iter().enumerate().skip(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interaction::Interaction;
    use crate::style::{DefaultClass, DefaultTheme, ScrollbarCatalog, SurfaceTone, TextMeasureCache, TooltipCatalog};
    use crate::text_edit::KeyModifiers;
    use ctk_scene::TextMeasurer;

    #[test]
    fn anchored_popover_insets_edges_and_preserves_the_toward_opener_hit_after_flip() {
        let mut style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        style.anchor_align = PlacementAlign::Center;
        style.anchor_gap = 12.;
        style.has_pointer = true;
        let vp = Rect::new(11., 17., 260., 180.);
        for (x, y) in [(vp.x, vp.y), (vp.max_x() - 30., vp.max_y() - 20.)] {
            let anchor = Rect::new(x, y, 30., 20.);
            let surface = PopoverSurface::place(anchor, Size::new(128., 72.), vp, 8., &style);
            let body = surface.outline.rect;
            assert!(body.x >= vp.x + 8. && body.max_x() <= vp.max_x() - 8.);
            assert!(body.y >= vp.y + 8. && body.max_y() <= vp.max_y() - 8.);
            let p = surface.outline.pointer.unwrap();
            let point = [p.base[0], if y == vp.y { body.y - 2. } else { body.max_y() + 2. }];
            let curve = ctk_scene::CornerCurve::SQUIRCLE;
            assert!(surface.outline.contains(point, curve) && surface.ink_bounds(&style).contains(point));
            assert!(!surface.outline.contains([body.x + 0.5, body.y + 0.5], curve));
            let spans = |pt| { let mut covered = false; surface.outline.input_rects(curve, |r| covered |= r.contains(pt)); covered };
            assert!(spans(point) && !spans([body.x + 0.5, body.y + 0.5]));
        }
    }

    #[test]
    fn anchored_popover_with_pinned_x_keeps_body_x_and_tracks_moved_anchor_with_pointer() {
        let mut style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        style.anchor_align = PlacementAlign::Center;
        style.anchor_gap = 12.;
        style.has_pointer = true;
        let vp = Rect::new(0., 0., 500., 300.);
        let size = Size::new(160., 80.);
        let anchor0 = Rect::new(240., 260., 32., 24.);
        let s0 = PopoverSurface::place_with_x(anchor0, size, vp, 8., &style, None);
        let x0 = s0.outline.rect.x;
        let tip0 = s0.outline.pointer.unwrap().tip[0];

        let anchor1 = Rect::new(190., 260., 32., 24.);
        let s1 = PopoverSurface::place_with_x(anchor1, size, vp, 8., &style, Some(x0));
        assert_eq!(s1.outline.rect.x, x0);
        assert_eq!(s1.outline.rect.y, s0.outline.rect.y);
        let tip1 = s1.outline.pointer.unwrap().tip[0];
        assert!(tip1 < tip0 && (tip1 - (anchor1.x + anchor1.width * 0.5).floor()).abs() <= 1.);

        let anchor2 = Rect::new(12., 260., 32., 24.);
        let s2 = PopoverSurface::place_with_x(anchor2, size, vp, 8., &style, Some(x0));
        assert_eq!(s2.outline.rect.x, x0);
        let tip2 = s2.outline.pointer.unwrap().tip[0];
        assert!(tip2 >= s2.outline.rect.x + style.surface.radius);

        let tight_vp = Rect::new(0., 0., 300., 300.);
        let s3 = PopoverSurface::place_with_x(anchor1, size, tight_vp, 8., &style, Some(400.));
        assert!(s3.outline.rect.max_x() <= tight_vp.max_x() - 8. + 0.01);
    }

    #[test]
    fn popup_touch_keeps_its_first_axis_until_release() {
        let viewport = Rect::new(0., 0., 320., 240.);
        let style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        let rows = (0..40).map(|n| PopupItemSpec::command(format!("Row {n}"), Some(n))).collect();
        stack.open_menu((), "Menu".into(), vec![rows], Rect::new(0., 0., 20., 20.), &style, 1);
        let pane = stack.root_menu().unwrap();
        assert!(pane.logical_size[1] < pane.natural_size[1]);
        let row = pane.items[2].rect;
        let at = pane.placement(viewport).rect;
        let start = [at.x + row.x + 10., at.y + row.y + row.height / 2.];
        assert_eq!(stack.hit_pane(start), Some((0, Some(2))));
        let finger = PointerSource::Touch { id: 7 };
        stack.touch_menu(finger, PointerPhase::Down, start, 1, 1, Policy::logical(1.));
        let horizontal = [start[0] + 30., start[1] - 8.];
        stack.touch_menu(finger, PointerPhase::Move, horizontal, 2, 2, Policy::logical(1.));
        assert_eq!(stack.root_menu().unwrap().scroll_y, 8.);
        let turn = [start[0], start[1] - 32.];
        stack.touch_menu(finger, PointerPhase::Move, turn, 3, 3, Policy::logical(1.));
        assert_eq!(stack.root_menu().unwrap().scroll_y, 32.);
        assert_eq!(stack.touch_menu(finger, PointerPhase::Up, start, 4, 4, Policy::logical(1.)), None);

        stack.scroll_pane_to(0, 0.);
        stack.touch_menu(finger, PointerPhase::Down, start, 5, 5, Policy::logical(1.));
        let below_slop = [start[0] + 30., start[1] - 7.];
        stack.touch_menu(finger, PointerPhase::Move, below_slop, 6, 6, Policy::logical(1.));
        assert_eq!(stack.root_menu().unwrap().scroll_y, 0.);
        stack.touch_menu(finger, PointerPhase::Move, turn, 7, 7, Policy::logical(1.));
        assert_eq!(stack.root_menu().unwrap().scroll_y, 32.);
        assert_eq!(stack.touch_menu(finger, PointerPhase::Up, turn, 8, 8, Policy::logical(1.)), None);

        stack.scroll_pane_to(0, 0.);
        stack.touch_menu(finger, PointerPhase::Down, start, 9, 9, Policy::logical(1.));
        assert_eq!(
            stack.touch_menu(finger, PointerPhase::Up, start, 1_000_000_009, 1_000_000_009, Policy::logical(1.)),
            Some(MenuTouchAction::Activate { level: 0, row: 2 })
        );

        let mut short = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        short.set_viewport(viewport);
        let few = (0..4).map(|n| PopupItemSpec::command(format!("Short {n}"), Some(n))).collect();
        short.open_menu((), "Short".into(), vec![few], Rect::new(0., 0., 20., 20.), &style, 1);
        let presented = short.presented_menu().unwrap();
        let (_, r0) = presented.panes[0].rows[0];
        let (_, r1) = presented.panes[0].rows[1];
        let p0 = [r0.x + r0.width * 0.5, r0.max_y() - 2.];
        let into_neighbour = [r0.x + r0.width * 0.5, r1.y + 4.];
        assert_eq!(short.hit_pane(into_neighbour), Some((0, Some(1))));
        short.touch_menu(finger, PointerPhase::Down, p0, 20, 20, Policy::logical(1.));
        short.touch_menu(finger, PointerPhase::Move, into_neighbour, 21, 21, Policy::logical(1.));
        assert_eq!(
            short.touch_menu(finger, PointerPhase::Up, into_neighbour, 22, 22, Policy::logical(1.)),
            Some(MenuTouchAction::Activate { level: 0, row: 0 }),
            "drifting into a neighbour within the expanded row margin activates the original row"
        );
        short.touch_menu(finger, PointerPhase::Down, p0, 30, 30, Policy::logical(1.));
        short.touch_menu(finger, PointerPhase::Move, [r0.max_x() + 9., p0[1]], 31, 31, Policy::logical(1.));
        short.touch_menu(finger, PointerPhase::Move, p0, 32, 32, Policy::logical(1.));
        assert_eq!(short.touch_menu(finger, PointerPhase::Up, p0, 33, 33, Policy::logical(1.)), None);
    }

    #[test]
    fn edge_popup_paints_the_same_shadow_union_as_its_native_surface_and_hits() {
        use ctk_scene::DrawCmd;
        let theme = DefaultTheme::dark();
        let mut style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        style.has_pointer = true;
        style.anchor_gap = 12.;
        style.anchor_align = PlacementAlign::Center;
        style.surface.shadow = crate::Shadow { color: style.surface.tint, offset: [-13., -6.], blur_radius: 1. };
        let viewport = Rect::new(0., 0., 320., 180.);
        let anchor = Rect::new(2., 151., 26., 16.);
        let mut menus = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        menus.set_viewport(viewport);
        menus.open_menu((), "Menu".into(), vec![vec![PopupItemSpec::command("Open", Some(()))]], anchor, &style, 1);
        let pane = menus.root_menu().unwrap();
        let at = pane.placement(viewport);
        assert_eq!(at.side, PlacementSide::Top);
        let pointer = menus.pane_pointer(0, pane, at).unwrap();
        let s = style.surface.shadow;
        let expected = at.rect.union(pointer.bounds()).union(at.rect.shadow_bounds(s.offset, s.blur_radius, 0.));
        assert!(expected.x < viewport.x && pointer.bounds().max_y() > at.rect.max_y() + 5.);
        let visible = expected.intersect(viewport);
        let bounds = menus.menu_bounds().unwrap();
        assert_eq!(bounds, visible);
        let scene = menus.menu_scene(DefaultClass, 1.5, &theme).unwrap();
        let actual: Vec<_> = scene.display_list.commands.iter().filter_map(|cmd| {
            let DrawCmd::ShadowSdf { offset, .. } = cmd else { return None; };
            Some((*offset, cmd.world_bounds(&scene.transforms)))
        }).collect();
        let expected = vec![(s.offset, at.rect.shadow_bounds(s.offset, s.blur_radius, 0.))];
        assert_eq!(actual, expected);
        for (point, inside) in [
            ([pointer.base[0], pointer.bounds().max_y() - 2.], true),
            ([at.rect.max_x() + 3., at.rect.y + 15.], false),
        ] {
            assert_eq!(scene.hit_regions.menu().unwrap().contains(point, scene.hit_regions.corner_curve()), inside);
            assert_eq!(menus.hit_pane(point).is_some(), inside);
        }
    }

    #[test]
    fn unchanged_menu_model_reflows_its_original_sections_and_restores_suppressed_icons() {
        let mut style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        style.label_list = true;
        let mut first = PopupItemSpec::command("First", Some(1));
        first.icon = Some(IconId::from_static("first"));
        let sections = vec![vec![first], vec![PopupItemSpec::command("Second", Some(2))]];
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(Rect::new(0., 0., 600., 400.));
        stack.open_menu((), "Menu".into(), sections, Rect::new(40., 40., 30., 20.), &style, 1);
        let menu = stack.root_menu().unwrap();
        let (id, rows_id, sep) = (menu.id, menu.rows_id, menu.separator_ys[0]);
        assert!(menu.items[0].icon.is_none());
        style.label_list = false;
        style.row_height += 11.;
        assert!(stack.refresh_menu(None, None, &style));
        let menu = stack.root_menu().unwrap();
        assert_eq!((menu.id, menu.rows_id), (id, rows_id));
        assert_eq!(menu.separator_ys, [sep+11.]);
        assert_eq!(menu.items[0].rect.height, style.row_height);
        assert_eq!(menu.items[0].icon, Some(IconId::from_static("first")));
        assert_eq!(menu.items[1].action, Some(2));
        assert!(!stack.refresh_menu(None, None, &style));
    }

    #[test]
    fn keep_open_checks_lay_out_as_check_rows_without_a_gutter_when_the_style_has_them() {
        let mut style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let check = crate::CheckboxCatalog::checkbox_style(&DefaultTheme::dark(), DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let mut toggle = PopupItemSpec::command("Toggle", Some(1));
        (toggle.selected, toggle.keep_open) = (Some(crate::ChoiceIndicator::Check(false)), true);
        let mut closing = PopupItemSpec::command("Closing check", Some(2));
        closing.selected = Some(crate::ChoiceIndicator::Check(true));
        let sections = || vec![vec![toggle.clone(), closing.clone(), PopupItemSpec::command("Plain", Some(3))]];
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(Rect::new(0., 0., 600., 400.));
        stack.open_menu((), "Menu".into(), sections(), Rect::new(40., 40., 30., 20.), &style, 1);
        let plain = stack.root_menu().unwrap().items.iter().map(|item| (item.rect.height, item.indicator_gutter)).collect::<Vec<_>>();
        assert_eq!(plain, [(style.row_height, true); 3]);
        style.check_row = Some(crate::MenuCheckRow { height: style.row_height + 2., pad_x: 8., radius: 6., fill: ctk_scene::Color::TRANSPARENT, check, label_indent: 0. });
        stack.open_menu((), "Menu".into(), sections(), Rect::new(40., 40., 30., 20.), &style, 2);
        let rows = stack.root_menu().unwrap().items.iter().map(|item| (item.rect.height, item.indicator_gutter)).collect::<Vec<_>>();
        assert_eq!(rows, [(style.row_height + 2., false), (style.row_height, true), (style.row_height, true)]);
    }

    #[test]
    fn menu_pointer_flips_at_the_viewport_edge_and_keeps_shadow_out_of_row_hits() {
        let viewport = Rect::new(0., 0., 300., 150.);
        let anchor = Rect::new(1., 122., 30., 20.);
        let mut style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        style.anchor_align = PlacementAlign::Center;
        style.anchor_gap = 12.;
        style.has_pointer = true;
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        stack.open_menu((), "Menu".into(), vec![vec![PopupItemSpec::command("First", Some(()))]], anchor, &style, 1);
        let pane = stack.root_menu().unwrap();
        let at = pane.placement(viewport);
        assert_eq!(at.side, PlacementSide::Top);
        let pointer = stack.pane_pointer(0, pane, at).unwrap();
        assert_eq!(pointer.bounds().max_y(), anchor.y);
        assert!(pointer.bounds().x >= at.rect.x + style.surface.radius);
        let surface = stack.menu_bounds().unwrap();
        assert_eq!(stack.hit_pane([pointer.bounds().x + pointer.bounds().width / 2., anchor.y - 2.]), Some((0, None)));
        assert_eq!(stack.hit_pane([at.rect.max_x() + 1., at.rect.y + 20.]), None);
        assert!(surface.max_x() > at.rect.max_x());
        let hits = stack.menu_scene(DefaultClass, 1., &DefaultTheme::dark()).unwrap().hit_regions;
        for (point, expected) in [
            ([at.rect.x + 0.5, at.rect.y + 0.5], false),
            ([at.rect.max_x() + 0.5, at.rect.y + 20.5], false),
            ([pointer.bounds().x + pointer.bounds().width / 2., anchor.y - 2.], true),
            ([at.rect.x + at.rect.width / 2., at.rect.y + 15.], true),
        ] {
            assert_eq!(hits.menu().unwrap().contains(point, hits.corner_curve()), expected, "window menu at {point:?}");
            assert_eq!(stack.hit_pane(point).is_some(), expected, "routed input at {point:?}");
        }
        assert!(stack.pane_pointer(1, pane, at).is_none());
        style.has_pointer = false;
        assert!(menu_pointer(at, anchor, &style).is_none());
    }

    #[test]
    fn widget_menus_and_submenus_keep_the_style_gap_while_contact_menus_open_at_the_point() {
        let theme = DefaultTheme::dark();
        let mut style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        (style.anchor_gap, style.submenu_gap) = (6., 6.);
        let viewport = Rect::new(0., 0., 500., 400.);
        let button = Rect::new(35., 6., 40., 20.);
        let mut more = PopupItemSpec::command("More", None);
        more.submenu = vec![vec![PopupItemSpec::command("Inner", Some(99))]];
        let rows = || vec![vec![PopupItemSpec::command("First", Some(1)), more.clone()]];
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        stack.open_menu((), "Menu".into(), rows(), button, &style, 1);
        let at = stack.root_menu().unwrap().placed_rect(viewport);
        assert_eq!(at.y, button.max_y() + 6.);
        assert!(stack.open_submenu(1, &style, viewport, 2));
        assert_eq!(stack.top_menu().unwrap().placed_rect(viewport).x, at.max_x() + 6.);
        stack.dismiss_all();
        let point = crate::overlay::pointer_anchor([200., 40.]);
        stack.open_menu((), "Menu".into(), rows(), point, &style, 3);
        assert_eq!(stack.root_menu().unwrap().placed_rect(viewport).y, point.max_y());
    }

    #[test]
    fn a_scrolling_menu_clips_its_scrollbar_to_the_rounded_outline() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let viewport = Rect::new(0., 0., 300., 175.);
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        stack.open_menu((), "Menu".into(), vec![(0..12).map(|i| PopupItemSpec::command(i.to_string(), Some(i))).collect()],
            Rect::new(35., 6., 40., 12.), &style, 1);
        let scene = stack.menu_scene(DefaultClass, 1., &theme).unwrap();
        let thumb_fill = theme.scrollbar_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE).thumb_fill.0;
        let thumb_clip = scene.display_list.commands.iter().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::QuadSdf { fill, clip, .. } if *fill == thumb_fill => Some(*clip),
            _ => None,
        }).expect("scrollbar thumb");
        let outline = stack.presented_menu().unwrap().panes[0].outline;
        let clip = scene.clips.resolved(thumb_clip.expect("scrollbar clipped to the menu"), &scene.transforms).unwrap();
        assert_eq!(clip, (outline.rect, outline.radii()));
    }

    #[test]
    fn the_menu_highlight_is_the_row_under_the_pointer_unless_the_keyboard_moved_last() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let viewport = Rect::new(0., 0., 300., 175.);
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        stack.open_menu((), "Menu".into(), vec![(0..12).map(|i| PopupItemSpec::command(i.to_string(), Some(i))).collect()],
            Rect::new(35., 6., 40., 12.), &style, 1);
        let at = stack.root_menu().unwrap().placed_rect(viewport);
        let still = [at.x + 40., at.y + 60.];
        let under = |stack: &PopupStack<(), u32>| stack.hit_pane(still).and_then(|(_, row)| row);
        assert!(stack.pointer_moved(still));
        let first = under(&stack);
        assert_eq!(stack.highlighted_item(), first, "motion highlights the row under the pointer");
        assert!(stack.scroll_menu(still, 40.));
        assert_ne!(under(&stack), first, "the wheel moved other rows under the still pointer");
        assert_eq!(stack.highlighted_item(), under(&stack), "the highlight is the row a click there would activate");
        let down = crate::KeyPress { keysym: crate::text_edit::KEYSYM_DOWN, utf8: String::new(), modifiers: Default::default() };
        assert!(matches!(stack.handle_menu_key(&down, &style, viewport, 2), MenuKeyOutcome::Moved(Some(_))));
        let chosen = stack.highlighted_item();
        stack.scroll_menu(still, -12.);
        assert_eq!(stack.highlighted_item(), chosen, "after a menu key the keyboard row stays highlighted while the pointer is still");
        assert!(stack.pointer_moved([still[0] + 1., still[1]]));
        assert_eq!(stack.highlighted_item(), under(&stack), "the next pointer motion takes the highlight back");
    }

    #[test]
    fn scrolled_menu_row_stays_within_the_same_padding_for_paint_and_hit_testing() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let viewport = Rect::new(0., 0., 300., 175.);
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        stack.open_menu((), "Menu".into(), vec![(0..8).map(|i| PopupItemSpec::command(i.to_string(), Some(i))).collect()],
            Rect::new(35., 6., 40., 12.), &style, 1);
        let at = stack.root_menu().unwrap().placed_rect(viewport);
        assert!(stack.scroll_menu([at.x + 40., at.y + 20.], 12.));
        assert!(stack.set_highlighted_with_mode(Some(0), false));
        let scene = stack.menu_scene(DefaultClass, 1., &theme).unwrap();
        let first = scene.display_list.commands.iter().find_map(|cmd| match cmd {
            ctk_scene::DrawCmd::TextRun(run) if run.text.as_ref() == "0" => run.clip, _ => None,
        }).expect("visible part of the hovered row");
        let (clip,radii) = scene.clips.resolved(first, &scene.transforms).unwrap();
        assert_eq!(clip.y, at.y+style.pad_y);
        assert!(radii.0[0] > 0.);
        assert_eq!(stack.hit_pane([at.x+40., at.y+1.]), Some((0,None)));
        assert_eq!(stack.hit_pane([at.x+40., clip.y+1.]), Some((0,Some(0))));
        assert!(!scene.hit_regions.opaque_at([at.x+0.5,at.y+0.5]));
    }

    #[test]
    fn native_popup_precedes_modal_children_and_focus_follows_its_highlighted_row() {
        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 300, tooltip: NodeId(4) };
        let canvas = NodeId(5);
        let dialog = NodeId(6);
        let mut frame = TreeBuilder::<()>::new(ids.root, canvas);
        frame.push_child(ids.root, canvas, Node::new(Role::Pane));
        frame.push_child(ids.root, dialog, Node::new(Role::Dialog));
        let mut frame = frame.finish_update(Node::new(Role::Window));
        let mut menus = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        let popup_tree = |menus: &PopupStack<(), ()>| ids.tree(menus, canvas, |item| item.label.clone());
        assert!(popup_tree(&menus).is_none());
        let style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let mut choice = PopupItemSpec::command("Choice", Some(()));
        choice.selected = Some(ChoiceIndicator::Radio(true));
        menus.open_menu((), "Menu".into(), vec![vec![choice]], Rect::ZERO, &style, 0);
        let menu = menus.top_menu().unwrap();
        ids.attach(&mut frame, &popup_tree(&menus).unwrap());
        let root = &frame.nodes.iter().find(|(id, _)| *id == ids.root).unwrap().1;
        assert_eq!(root.children(), &[canvas, ids.pane_node(menu.id), dialog]);
        assert_eq!(frame.focus, ids.item_node(menu.rows_id, 0));
        let theme = DefaultTheme::dark();
        let hover = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::HOVER.with(Interaction::SELECTED, true)).item_fill;
        let lit = |menus: &PopupStack<(), ()>| menus.menu_scene(DefaultClass, 1., &theme).unwrap().display_list.commands.iter()
            .any(|c| matches!(c, ctk_scene::DrawCmd::QuadSdf { fill, .. } if *fill == hover.0));
        assert!(!lit(&menus), "a pointer-opened menu paints no highlight on its checked row");
        assert!(menus.set_highlighted_with_mode(Some(0), false));
        assert!(lit(&menus));
    }

    #[test]
    fn a_menu_switch_morphs_one_surface_from_the_old_menu_to_the_new_without_a_gap_or_fade() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let spring = crate::MotionTokens::DEFAULT.popup().switch;
        let ms = 1_000_000;
        let rows = |labels: &[&str]| vec![labels.iter().map(|label| PopupItemSpec::command(*label, Some(()))).collect()];
        let covers = |outer: Rect, inner: Rect| inner.x >= outer.x - 0.01 && inner.y >= outer.y - 0.01 && inner.max_x() <= outer.max_x() + 0.01 && inner.max_y() <= outer.max_y() + 0.01;
        let frame = |menus: &PopupStack<u8, ()>| {
            let bounds = menus.menu_bounds().expect("menu bounds on every frame");
            let scene = menus.menu_scene(DefaultClass, 1., &theme).unwrap();
            let layer = scene.display_list.layers.last().expect("reserved menu layer");
            let pane = scene.display_list.commands.iter().find_map(|command| match command {
                ctk_scene::DrawCmd::Popover { outline, .. } => Some(outline.rect),
                _ => None,
            }).expect("the pane fill");
            let input = scene.hit_regions.menu().unwrap().panes.iter().map(|p| p.outline.rect).reduce(Rect::union).unwrap();
            (menus.menu_surface_id(), bounds, pane, scene.effects.effective_opacity(layer.effect), input)
        };
        for reduced in [false, true] {
            for step in [16_666_667, 8_333_333, 23 * ms] {
                let mut menus = PopupStack::<u8, ()>::new(ctk_scene::CornerCurve::SQUIRCLE);
                menus.set_viewport(Rect::new(0., 0., 1200., 800.));
                menus.set_reduced_motion(reduced);
                menus.open_menu(1, "File".into(), rows(&["New", "Open"]), Rect::new(100., 10., 40., 20.), &style, 0);
                menus.step_motion(500 * ms);
                let (id, old_surface, old_pane, _, _) = frame(&menus);
                let old_rows = menus.menus[0].rows_id;
                menus.open_menu(2, "Adjustments".into(), rows(&["Brightness and contrast", "Curves", "Hue and saturation", "Levels"]),
                    Rect::new(420., 10., 120., 20.), &style, 1_000 * ms);
                assert_ne!(menus.menus[0].rows_id, old_rows, "the new menu's rows are new accessible nodes");
                let new_surface = menus.panes_bounds(&menus.menus).unwrap();
                let new_pane = menus.menus[0].placed_rect(menus.viewport());
                let settle_ns = (spring.curve().spring_settle_from(-(new_pane.x - old_pane.x).abs().max((new_pane.width - old_pane.width).abs()), 0.0, 0.25).unwrap() * 1e9) as u64;
                let (mut now, mut panes) = (1_000 * ms, Vec::new());
                loop {
                    let moving = menus.step_motion(now);
                    let (shown, surface, pane, opacity, input) = frame(&menus);
                    assert_eq!((shown, opacity), (id, 1.0), "one opaque surface on every frame of the switch");
                    assert!((input.x - pane.x).abs() < 0.5 && (input.width - pane.width).abs() < 0.5,
                        "input matches the painted morphing pane: {input:?} vs {pane:?}");
                    let presented = menus.presented_menu().unwrap();
                    for &(_, row_rect) in presented.panes[0].rows.iter() {
                        assert!(row_rect.max_y() <= pane.max_y() + 0.5 && row_rect.y >= pane.y - 0.5,
                            "published row must clip to moving pane: {row_rect:?} vs {pane:?}");
                    }
                    let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 100, tooltip: NodeId(3) };
                    let a11y_tree = ids.menu_tree(&menus, NodeId(1), |item| item.label.clone()).unwrap();
                    for (_, node) in &a11y_tree.nodes {
                        if node.role() == Role::MenuItem && let Some(b) = node.bounds() {
                            assert!(b.y1 as f32 <= pane.max_y() + 0.5 && b.y0 as f32 >= pane.y - 0.5,
                                "a11y menu item must clip to moving pane: {b:?} vs {pane:?}");
                        }
                    }
                    let (row_idx, row_rect) = presented.panes[0].rows[0];
                    let center = [row_rect.x + row_rect.width * 0.5, row_rect.y + row_rect.height * 0.5];
                    assert_eq!(menus.hit_pane(center), Some((0, Some(row_idx))));
                    assert!(menus.menu_matches_row(presented.generation, presented.panes[0].rows_id, Some(row_idx), center));
                    assert!(covers(surface, pane) && covers(old_surface.union(new_surface), surface), "the surface covers the morphing pane: {surface:?} {pane:?}");
                    panes.push(pane);
                    if !moving { break; }
                    assert!(!reduced, "low motion swaps in one frame");
                    now += step;
                    assert!(now <= 1_000 * ms + settle_ns + step, "the morph settles within the spring's settle time");
                }
                let (_, surface, pane, _, _) = frame(&menus);
                assert_eq!((surface, pane.x), (new_surface, new_pane.x), "it ends on the new menu's rect");
                assert!(reduced || panes.windows(2).all(|pair| pair[1].x >= pair[0].x && pair[1].height >= pair[0].height) && panes[0].x < new_pane.x,
                    "the pane slides and grows toward the new menu without overshoot: {panes:?}");
            }
        }
    }

    #[test]
    fn popup_fades_settle_within_their_tokens_keep_input_live_and_are_instant_under_reduced_motion() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let motion = crate::MotionTokens::DEFAULT.popup();
        let ms = 1_000_000;
        let mut menus = PopupStack::<u8, ()>::new(ctk_scene::CornerCurve::SQUIRCLE);
        menus.set_viewport(Rect::new(0., 0., 800., 600.));
        let root = |menus: &PopupStack<u8, ()>| {
            let scene = menus.menu_scene(DefaultClass, 1., &theme).unwrap();
            let layer = scene.display_list.layers.last().expect("reserved menu layer");
            let painted = scene.display_list.commands.iter().find_map(|command| match command {
                ctk_scene::DrawCmd::Popover { outline, .. } => Some(scene.transforms.transform_rect(layer.transform, outline.rect)),
                _ => None,
            });
            (scene.effects.effective_opacity(layer.effect), scene.transforms.get(layer.transform).unwrap().scale[0], scene.hit_regions, painted)
        };
        menus.open_menu(1, "A".into(), vec![vec![PopupItemSpec::command("Row", Some(()))]], Rect::new(100., 10., 40., 20.), &style, 1_000 * ms);
        assert!(menus.step_motion(1_000 * ms));
        let (opacity, scale, first_hits, first_painted) = root(&menus);
        assert_eq!((opacity, scale), (0., motion.scale));
        let first_pane = &first_hits.menu().expect("open menu").panes[0];
        let first_painted = first_painted.expect("painted popover");
        assert!((first_pane.outline.rect.x - first_painted.x).abs() < 0.5 && (first_pane.outline.rect.width - first_painted.width).abs() < 0.5);
        assert!(menus.step_motion(1_000 * ms + motion.open.as_nanos() as u64 / 2));
        let (opacity, scale, hits, mid_painted) = root(&menus);
        assert!(opacity > 0.5 && opacity < 1. && scale > motion.scale && scale < 1., "{opacity} {scale}");
        let mid_pane = &hits.menu().expect("mid-fade menu").panes[0];
        let mid_painted = mid_painted.expect("mid-fade painted popover");
        assert!((mid_pane.outline.rect.x - mid_painted.x).abs() < 0.5 && (mid_pane.outline.rect.width - mid_painted.width).abs() < 0.5);
        assert!(mid_pane.outline.rect.width > first_pane.outline.rect.width, "transformed hits grow with entrance scale");
        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 100, tooltip: NodeId(3) };
        let a11y_tree = ids.menu_tree(&menus, NodeId(1), |item| item.label.clone()).unwrap();
        let a11y_menu = a11y_tree.nodes.iter().find(|(_, n)| n.role() == Role::Menu).unwrap().1.bounds().unwrap();
        assert!((a11y_menu.x0 as f32 - mid_painted.x).abs() < 0.5 && ((a11y_menu.x1 - a11y_menu.x0) as f32 - mid_painted.width).abs() < 0.5);
        let (row_idx, row_rect) = mid_pane.rows[0];
        let press = [row_rect.x + row_rect.width * 0.5, row_rect.y + row_rect.height * 0.5];
        assert!(menus.menu_matches_row(hits.menu().unwrap().generation, mid_pane.rows_id, Some(row_idx), press));
        assert_eq!(menus.hit_pane(press), Some((0, Some(row_idx))));
        assert!(!menus.step_motion(1_000 * ms + motion.open.as_nanos() as u64));
        assert_eq!((root(&menus).0, root(&menus).1), (1., 1.));
        menus.open_menu(2, "B".into(), vec![vec![PopupItemSpec::command("Row", Some(()))]], Rect::new(150., 10., 40., 20.), &style, 2_000 * ms);
        assert!(menus.step_motion(2_000 * ms));
        assert_eq!((root(&menus).0, root(&menus).1), (1., 1.), "a switch never fades");
        assert!(!menus.step_motion(2_000 * ms + 400 * ms));
        assert!(menus.menu_takes_input());
        assert!(menus.close_menu() && menus.top_menu().is_none());
        assert!(menus.menu_scene(DefaultClass, 1., &theme).is_some());
        assert!(!menus.menu_takes_input(), "a fading menu takes no input from the moment it closes");
        assert!(menus.presented_menu().is_none(), "hits drop immediately on close");
        assert!(menus.step_motion(2_500 * ms));
        let (opacity, _, hits, _) = root(&menus);
        assert!(opacity == 1. && hits.menu().is_none());
        assert!(menus.step_motion(2_500 * ms + motion.close.as_nanos() as u64 / 2) && root(&menus).0 < 1.);
        assert!(!menus.step_motion(2_500 * ms + motion.close.as_nanos() as u64));
        assert!(menus.menu_scene(DefaultClass, 1., &theme).is_none());
        let tip_style = theme.tooltip_style(Default::default(), SurfaceTone::Opaque);
        let tip = |menus: &PopupStack<u8, ()>| {
            let scene = menus.surface_scene(crate::PopupSlot::Tooltip, DefaultClass, 1., &theme).unwrap();
            (scene.effects.effective_opacity(ctk_scene::EffectId::ROOT), scene.transforms.world_offset(ctk_scene::TransformId::ROOT)[1])
        };
        menus.derive_tooltip(Some(("Tip".into(), Rect::new(100., 10., 40., 20.))), false, &tip_style, 3_000 * ms);
        assert!(menus.tick_tooltip(3_000 * ms + TOOLTIP_DELAY_NS, &tip_style));
        assert!(menus.step_motion(3_000 * ms + TOOLTIP_DELAY_NS));
        assert_eq!(tip(&menus), (0., -motion.offset));
        assert!(!menus.step_motion(3_000 * ms + TOOLTIP_DELAY_NS + motion.hint.as_nanos() as u64));
        assert_eq!(tip(&menus), (1., 0.));
        menus.close_tooltip();
        menus.set_reduced_motion(true);
        menus.open_menu(1, "A".into(), vec![vec![PopupItemSpec::command("Row", Some(()))]], Rect::new(100., 10., 40., 20.), &style, 4_000 * ms);
        assert!(!menus.step_motion(4_000 * ms) && !menus.is_animating());
        assert_eq!((root(&menus).0, root(&menus).1), (1., 1.));
        assert!(menus.close_menu() && menus.menu_scene(DefaultClass, 1., &theme).is_none());
        menus.derive_tooltip(Some(("Tip".into(), Rect::new(100., 10., 40., 20.))), false, &tip_style, 5_000 * ms);
        assert!(menus.tick_tooltip(5_000 * ms + TOOLTIP_DELAY_NS, &tip_style));
        assert!(!menus.is_animating() && tip(&menus) == (1., 0.));
    }

    #[test]
    fn tooltip_native_surface_uses_the_accessible_placement_including_edge_clamping() {
        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 300, tooltip: NodeId(4) };
        let style = DefaultTheme::light().tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let viewport = Rect::new(0., 0., 1440., 900.);
        let mut stack = PopupStack::<(), ()>::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        for anchor in [Rect::new(700., 535., 20., 24.), Rect::new(1372., 535., 20., 24.), Rect::new(6., 48., 36., 36.)] {
            stack.open_tooltip("Drag to move panel".into(), anchor, &style, 0);
            let spec = stack.surface_spec(crate::PopupSlot::Tooltip, 1., || 0).unwrap();
            let [width, height] = spec.logical_size.map(|n| n as f32);
            let x = (anchor.x + (anchor.width - width) * 0.5).clamp(0., viewport.width - width);
            let expected = Rect::new(x, anchor.max_y() + TOOLTIP_ANCHOR_GAP, width, height);
            assert_eq!(spec.placed_origin, Some([expected.x, expected.y]));
            let tree = ids.tree(&stack, ids.root, |item| item.label.clone()).unwrap();
            let node = tree.nodes.iter().find(|(id, _)| *id == ids.tooltip).unwrap();
            assert_eq!(node.1.bounds(), Some(ak_rect(expected)));
        }
    }

    #[test]
    fn tooltip_anchor_motion_does_not_restart_the_same_tip() {
        use crate::style::{DefaultClass, DefaultTheme, SurfaceTone, TooltipCatalog};
        let style = DefaultTheme::dark().tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let mut stack = PopupStack::<u64, u64>::new(ctk_scene::CornerCurve::SQUIRCLE);
        let a = Rect::new(10., 20., 30., 20.);
        let b = a.translate(5., 0.);
        stack.derive_tooltip(Some(("Brush".into(), a)), false, &style, 1);
        let due = stack.next_timer_ns().unwrap();
        stack.derive_tooltip(Some(("Brush".into(), b)), true, &style, 10);
        assert_eq!(stack.next_timer_ns(), Some(due));
        assert!(stack.tick_tooltip(due, &style));
        let tip = stack.tooltip().unwrap();
        let id = tip.id;
        assert_eq!(tip.anchor_rect, b);
        stack.derive_tooltip(Some(("Brush".into(), a)), true, &style, due + 1);
        assert_eq!(stack.tooltip().map(|tip| (tip.id, tip.anchor_rect)), Some((id, a)));
        let rev = stack.content_rev();
        assert!(!stack.derive_tooltip(Some(("Brush".into(), a)), true, &style, due + 2));
        assert_eq!(stack.content_rev(), rev);
        assert!(stack.derive_tooltip(Some(("Eraser".into(), b)), false, &style, due + 3));
        assert_eq!(stack.tooltip().unwrap().id, id);
        assert!(stack.derive_tooltip(None, false, &style, due + 4));
        assert!(stack.tooltip().is_none());
        assert!(stack.derive_tooltip(Some(("Pen".into(), a)), false, &style, due + 5));
        assert!(stack.tooltip().is_some());
        assert!(stack.derive_tooltip(None, false, &style, due + 6));
        let expiry = stack.next_timer_ns().unwrap();
        assert!(!stack.tick_tooltip(expiry, &style));
        assert!(stack.next_timer_ns().is_none());
        assert!(!stack.derive_tooltip(Some(("Pen".into(), a)), false, &style, expiry + 1));
        assert_eq!(stack.next_timer_ns(), Some(expiry + 1 + TOOLTIP_DELAY_NS));
    }

    #[test]
    fn popup_stack_arm_tooltip_waits_500ms_and_navigates_submenus() {
        let theme = DefaultTheme::dark();
        let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let mut stack: PopupStack<&str, u32> = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);

        assert!(!stack.derive_tooltip(Some(("Tip".into(), Rect::new(10.0, 20.0, 30.0, 20.0))), false, &tip_style, 1_000));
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
        save.selected = Some(ChoiceIndicator::Check(true));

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
        assert!(stack.top_menu().is_none());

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

    #[test]
    fn a3_menu_items_carry_their_place_in_the_menu_and_their_shortcut() {
        let theme = DefaultTheme::dark();
        let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let mut stack: PopupStack<&str, u32> = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(Rect::new(0.0, 0.0, 270.0, 700.0));
        let mut copy = PopupItemSpec::command("Copy", Some(1));
        copy.shortcut = Some("Ctrl+C".into());
        let paste = PopupItemSpec::command("Paste", Some(2));
        let mut grid = PopupItemSpec::command("Show Grid", Some(3));
        grid.selected = Some(ChoiceIndicator::Check(false));
        stack.open_menu("edit", "Edit".into(), vec![vec![PopupItemSpec::heading("Clipboard"), copy, paste], vec![grid]], Rect::new(40.0, 48.0, 60.0, 26.0), &menu_style, 100);
        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 300, tooltip: NodeId(4) };
        let tree = ids.tree(&stack, ids.root, |row| row.label.clone()).unwrap();
        let item = |label: &str| tree.nodes.iter().find(|(_, node)| node.label() == Some(label)).unwrap().1.clone();
        let position = |label: &str| item(label).position_in_set();
        assert_eq!([position("Copy"), position("Paste"), position("Show Grid"), position("Clipboard")], [Some(0), Some(1), Some(2), None]);
        let menu = tree.nodes.iter().find(|(_, node)| node.role() == Role::Menu).unwrap();
        assert_eq!(menu.1.size_of_set(), Some(3));
        assert_eq!((item("Copy").keyboard_shortcut(), item("Paste").keyboard_shortcut()), (Some("Ctrl+C"), None));
    }

    #[test]
    fn menu_handles_headings_per_section_gutter_keep_open_and_explicit_submenu_navigation() {
        let theme = DefaultTheme::dark();
        let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let mut stack: PopupStack<&str, u32> = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        let vp = Rect::new(0.0, 0.0, 270.0, 700.0);
        stack.set_viewport(vp);

        let heading = PopupItemSpec::heading("Guides");
        assert!(heading.heading && !heading.is_interactive());

        let mut toggle = PopupItemSpec::command("Show Grid", Some(10));
        toggle.selected = Some(ChoiceIndicator::Check(true));
        toggle.keep_open = true;
        let sibling = PopupItemSpec::command("Show Rulers", Some(11));

        let sub_item = PopupItemSpec::command("3×3", Some(20));
        let mut parent_sub = PopupItemSpec::command("Grid Size", None);
        parent_sub.submenu = vec![vec![sub_item]];
        parent_sub.has_submenu = true;

        let anchor = Rect::new(40.0, 48.0, 60.0, 26.0);
        stack.open_menu(
            "view",
            "View".into(),
            vec![vec![heading, toggle, sibling], vec![parent_sub]],
            anchor,
            &menu_style,
            100,
        );
        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 300, tooltip: NodeId(4) };
        let tree = ids.tree(&stack, ids.root, |row| row.label.clone()).unwrap();
        let grid = &tree.nodes.iter().find(|(_, node)| node.label() == Some("Show Grid")).unwrap().1;
        assert_eq!((grid.role(), grid.toggled()), (Role::MenuItemCheckBox, Some(toggled(true))));
        let presented = stack.presented_menu().unwrap();
        let bounds = stack.menu_bounds().unwrap();
        let pane = stack.root_menu().unwrap().placed_rect(stack.viewport());
        assert_eq!((presented.generation, presented.panes.len()), (stack.root_menu().unwrap().id, 1));
        assert_eq!(presented.panes[0].outline.rect, pane);
        assert_eq!(pane.intersect(bounds), pane);
        assert!(stack.surface_spec(crate::PopupSlot::Tooltip, 2., || panic!("empty slot read theme")).is_none());
        let sub_row = {
            let root = stack.top_menu().unwrap();
            assert!(!root.items[0].indicator_gutter);
            assert!(root.items[1].indicator_gutter);
            assert!(root.items[2].indicator_gutter);
            assert!(root.items[3].indicator_gutter);
            root.items[3].rect
        };

        let upd = stack.activate_menu_item(1, |a| a);
        assert_eq!(upd.intents_iter().copied().collect::<Vec<_>>(), vec![10]);
        assert!(stack.top_menu().is_some());

        let hit_pt = [pane.x + sub_row.x + sub_row.width * 0.5, pane.y + sub_row.y + sub_row.height * 0.5];
        assert!(stack.hover_menu_item(stack.hit_pane(hit_pt)));
        assert_eq!(stack.depth(), 1);
        assert_eq!(stack.hit_pane(hit_pt), Some((0, Some(3))));
        assert!(stack.activate_menu_item(3, |a| a).consumed);
        assert_eq!(stack.depth(), 2);
        let sub = stack.top_menu().unwrap();
        assert_eq!(sub.anchor_rect, anchor);
        let back = sub.items.last().unwrap().index;
        assert!(stack.is_back_item(back));
        assert!(stack.activate_menu_item(back, |a| a).consumed);
        assert_eq!(stack.depth(), 1);
        assert_eq!(stack.highlighted_item(), Some(3));
        assert!(stack.activate_menu_item(3, |a| a).consumed);
        let upd = stack.activate_menu_item(0, |a| a);
        assert_eq!(upd.intents_iter().copied().collect::<Vec<_>>(), vec![20]);
        assert!(stack.top_menu().is_none());
    }

    #[test]
    fn menu_item_hover_and_touch_hold_show_tooltip_beside_menu_without_choosing() {
        let theme = DefaultTheme::dark();
        let menu_style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let tip_style = theme.tooltip_style(DefaultClass, SurfaceTone::Opaque);
        let viewport = Rect::new(0.0, 0.0, 800.0, 600.0);
        let mut stamp = PopupItemSpec::command("Stamp", Some(1u32));
        stamp.tooltip = Some(TooltipContent::titled("Stamp", "A stamp image is placed along the stroke."));
        let mut dry = PopupItemSpec::command("Dry media", Some(2u32));
        dry.tooltip = Some(TooltipContent::titled("Dry media", "Graphite simulation."));
        let plain = PopupItemSpec::command("Plain", Some(3u32));
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(viewport);
        stack.open_menu("type", "Type".into(), vec![vec![stamp, dry, plain]], Rect::new(40.0, 120.0, 36.0, 36.0), &menu_style, 10);

        let pane = stack.root_menu().unwrap();
        let placed = pane.placed_rect(viewport);
        let row_pt = |idx: usize| {
            let r = pane.items[idx].rect;
            [placed.x + r.x + r.width * 0.5, placed.y + r.y + r.height * 0.5]
        };
        let (p0, p1, p2) = (row_pt(0), row_pt(1), row_pt(2));

        assert!(stack.pointer_moved_at(p0, &tip_style, 100));
        assert!(stack.tooltip().is_none());
        assert_eq!(stack.next_timer_ns(), Some(100 + TOOLTIP_DELAY_NS));
        assert!(stack.tick_tooltip(100 + TOOLTIP_DELAY_NS, &tip_style));
        let tip = stack.tooltip().unwrap();
        let tip_rect = tip.placed_rect(viewport);
        assert!(tip_rect.x >= placed.max_x() + TOOLTIP_ANCHOR_GAP - 0.1, "tooltip sits beside the menu: {tip_rect:?} vs {placed:?}");
        assert!(matches!(&tip.kind, PopupKind::Tooltip(c) if c.title.as_deref() == Some("Stamp")));

        assert!(stack.pointer_moved_at(p1, &tip_style, 100 + TOOLTIP_DELAY_NS + 10));
        assert!(matches!(&stack.tooltip().unwrap().kind, PopupKind::Tooltip(c) if c.title.as_deref() == Some("Dry media")));

        assert!(stack.pointer_moved_at(p2, &tip_style, 100 + TOOLTIP_DELAY_NS + 20));
        assert!(stack.tooltip().is_none());

        let policy = Policy::logical(1.0);
        let finger = PointerSource::Touch { id: 5 };
        assert_eq!(stack.touch_menu(finger, PointerPhase::Down, p0, 2_000_000_000, 2_000_000_000, policy), None);
        assert_eq!(stack.next_timer_ns(), Some(2_000_000_000 + policy.hold_ns()));
        assert!(stack.tick_tooltip(2_000_000_000 + policy.hold_ns(), &tip_style));
        assert!(matches!(&stack.tooltip().unwrap().kind, PopupKind::Tooltip(c) if c.title.as_deref() == Some("Stamp")));
        assert_eq!(stack.touch_menu(finger, PointerPhase::Up, p0, 2_000_000_000 + policy.hold_ns() + 50_000_000, 2_000_000_000 + policy.hold_ns() + 50_000_000, policy), None);
        assert!(stack.tooltip().is_some());
        assert!(stack.top_menu().is_some());

        assert!(stack.close_menu());
        assert!(stack.tooltip().is_none());
    }

    #[test]
    fn wheel_scroll_before_click_rejects_mismatched_presented_row_until_next_present() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let mut stack = PopupStack::<u8, usize>::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(Rect::new(0., 0., 800., 180.));
        stack.set_reduced_motion(true);
        let items: Vec<_> = (0..12).map(|i| PopupItemSpec::command(format!("Row {i}"), Some(i))).collect();
        stack.open_menu(1, "Long".into(), vec![items], Rect::new(80., 10., 40., 20.), &style, 0);
        let presented = stack.presented_menu().expect("presented menu");
        let pane = &presented.panes[0];
        let (row0, rect0) = pane.rows[0];
        assert_eq!(row0, 0);
        let pt = [rect0.x + rect0.width * 0.5, rect0.y + rect0.height * 0.5];
        assert_eq!(pane.hit_row(pt), Some(0));
        assert!(stack.menu_matches_row(presented.generation, pane.rows_id, Some(0), pt));

        assert!(stack.scroll_menu(pt, rect0.height));
        assert!(!stack.menu_matches_row(presented.generation, pane.rows_id, Some(0), pt),
            "click captured against the pre-scroll frame must not activate the newly scrolled-in row");
        assert!(!stack.menu_matches_touch(presented.generation, pane.rows_id, PointerPhase::Down, Some(0), pt));

        let next = stack.presented_menu().expect("post-scroll presented menu");
        let next_pane = &next.panes[0];
        let new_row = next_pane.hit_row(pt).expect("row visible after scroll");
        assert_ne!(new_row, 0);
        assert!(stack.menu_matches_row(next.generation, next_pane.rows_id, Some(new_row), pt));
    }

    #[test]
    fn closing_a_submenu_under_a_finger_clears_touch_on_up_and_cancel_so_parent_taps_still_work() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let policy = Policy::logical(1.0);
        for end_phase in [PointerPhase::Up, PointerPhase::Cancel] {
            let mut stack = PopupStack::<u8, usize>::new(ctk_scene::CornerCurve::SQUIRCLE);
            stack.set_viewport(Rect::new(0., 0., 800., 600.));
            stack.set_reduced_motion(true);
            let mut sub = PopupItemSpec::command("Submenu", None);
            sub.submenu = vec![vec![PopupItemSpec::command("Child", Some(2))]];
            let parent_item = PopupItemSpec::command("Parent", Some(1));
            stack.open_menu(1, "Root".into(), vec![vec![sub, parent_item]], Rect::new(40., 20., 60., 24.), &style, 0);
            assert!(stack.open_submenu_with_mode(0, false, false));
            assert_eq!(stack.depth(), 2);

            let presented = stack.presented_menu().expect("open parent + child");
            let child_pane = &presented.panes[1];
            let (child_row, child_rect) = child_pane.rows[0];
            let child_pt = [child_rect.x + child_rect.width * 0.5, child_rect.y + child_rect.height * 0.5];
            assert!(stack.menu_matches_touch(presented.generation, child_pane.rows_id, PointerPhase::Down, Some(child_row), child_pt));
            let f1 = PointerSource::Touch { id: 11 };
            let f2 = PointerSource::Touch { id: 12 };
            assert_eq!(stack.touch_menu(f1, PointerPhase::Down, child_pt, 100, 100, policy), None);

            assert!(stack.close_submenu());
            assert_eq!(stack.depth(), 1);
            assert!(stack.menu_matches_touch(presented.generation, child_pane.rows_id, end_phase, None, child_pt),
                "{end_phase:?} must still reach touch_menu after child submenu closes");
            assert_eq!(stack.touch_menu(f1, end_phase, child_pt, 200, 200, policy), None);

            let parent_presented = stack.presented_menu().expect("parent still open");
            let parent_pane = &parent_presented.panes[0];
            let (parent_row, parent_rect) = parent_pane.rows[1];
            let parent_pt = [parent_rect.x + parent_rect.width * 0.5, parent_rect.y + parent_rect.height * 0.5];
            assert!(stack.menu_matches_touch(parent_presented.generation, parent_pane.rows_id, PointerPhase::Down, Some(parent_row), parent_pt));
            assert_eq!(stack.touch_menu(f2, PointerPhase::Down, parent_pt, 300, 300, policy), None);
            assert!(stack.menu_matches_touch(parent_presented.generation, parent_pane.rows_id, PointerPhase::Up, None, parent_pt));
            assert_eq!(
                stack.touch_menu(f2, PointerPhase::Up, parent_pt, 320, 320, policy),
                Some(MenuTouchAction::Activate { level: 0, row: parent_row }),
                "a tap on the parent menu must still activate after child {end_phase:?}"
            );
        }
    }

    fn ios_exposed_nodes(tree: &accesskit::TreeUpdate) -> Vec<(NodeId, &Node)> {
        let map: std::collections::HashMap<NodeId, &Node> = tree.nodes.iter().map(|(id, node)| (*id, node)).collect();
        let non_scroll = |node: &Node| {
            [
                Action::Click,
                Action::Focus,
                Action::Increment,
                Action::Decrement,
                Action::Expand,
                Action::Collapse,
                Action::CustomAction,
                Action::ReplaceSelectedText,
                Action::SetTextSelection,
                Action::SetValue,
            ]
            .into_iter()
            .any(|action| node.supports_action(action))
        };
        let is_leaf = |node: &Node| {
            non_scroll(node)
                || node.toggled().is_some()
                || node.value().is_some()
                || node.numeric_value().is_some()
                || node.children().is_empty()
        };
        fn walk<'a>(
            id: NodeId,
            root: NodeId,
            map: &std::collections::HashMap<NodeId, &'a Node>,
            is_leaf: &impl Fn(&Node) -> bool,
            out: &mut Vec<(NodeId, &'a Node)>,
        ) {
            let Some(&node) = map.get(&id) else { return };
            if id != root && is_leaf(node) {
                out.push((id, node));
                return;
            }
            for &child in node.children() {
                walk(child, root, map, is_leaf, out);
            }
        }
        let root = tree.tree.as_ref().map_or(NodeId(1), |info| info.root);
        let mut exposed = Vec::new();
        walk(root, root, &map, &is_leaf, &mut exposed);
        exposed
    }

    #[test]
    fn popup_menu_a11y_exposes_single_scrollable_and_submenu_items_under_container_leaf_rules() {
        let theme = DefaultTheme::dark();
        let style = theme.menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let ids = PopupA11yIds { root: NodeId(1), menu: NodeId(2), item_base: 300, tooltip: NodeId(4) };

        let mut single: PopupStack<&str, u32> = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        single.set_viewport(Rect::new(0.0, 0.0, 800.0, 600.0));
        single.set_reduced_motion(true);
        let copy = PopupItemSpec::command("Copy", Some(1));
        let mut grid = PopupItemSpec::command("Show Grid", Some(2));
        grid.selected = Some(ChoiceIndicator::Check(true));
        let mut radio = PopupItemSpec::command("3x3", Some(3));
        radio.selected = Some(ChoiceIndicator::Radio(false));
        single.open_menu(
            "edit",
            "Edit".into(),
            vec![vec![PopupItemSpec::heading("Section"), copy, grid, radio]],
            Rect::new(40.0, 48.0, 60.0, 26.0),
            &style,
            100,
        );
        let single_tree = ids.tree(&single, ids.root, |row| format!("item-{}", row.label.to_lowercase())).unwrap();
        let (_, menu_node) = single_tree.nodes.iter().find(|(_, n)| n.role() == Role::Menu).expect("Role::Menu");
        assert!(!menu_node.supports_action(Action::Collapse), "Role::Menu must not carry Action::Collapse");
        assert_eq!(menu_node.is_expanded(), None, "Role::Menu must not carry expanded state");
        let exposed = ios_exposed_nodes(&single_tree);
        let labels: Vec<&str> = exposed.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(labels.contains(&"Copy") && labels.contains(&"Show Grid") && labels.contains(&"3x3"), "exposed={labels:?}");
        let (copy_id, copy_node) = exposed.iter().find(|(_, n)| n.label() == Some("Copy")).copied().unwrap();
        assert_eq!(copy_node.author_id(), Some("item-copy"));
        assert!(copy_node.supports_action(Action::Click));
        let activated = ids.handle_action(&mut single, copy_id, Action::Click, |a| a).unwrap();
        assert_eq!(activated.intents_iter().copied().collect::<Vec<_>>(), vec![1]);

        let mut long: PopupStack<&str, usize> = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        long.set_viewport(Rect::new(0.0, 0.0, 800.0, 160.0));
        long.set_reduced_motion(true);
        let items: Vec<_> = (0..12).map(|i| PopupItemSpec::command(format!("Row {i}"), Some(i))).collect();
        long.open_menu("long", "Long".into(), vec![items], Rect::new(40.0, 10.0, 40.0, 20.0), &style, 100);
        let long_tree = ids.tree(&long, ids.root, |row| format!("row-{}", row.index)).unwrap();
        let (long_menu_id, long_menu) = long_tree.nodes.iter().find(|(_, n)| n.role() == Role::Menu).unwrap();
        assert!(long_menu.supports_action(Action::ScrollDown) && long_menu.supports_action(Action::ScrollUp));
        assert!(!long_menu.supports_action(Action::Collapse));
        assert_eq!(long_menu.is_expanded(), None);
        let long_exposed = ios_exposed_nodes(&long_tree);
        assert!(long_exposed.iter().any(|(_, n)| n.label() == Some("Row 0")));
        assert!(long_exposed.iter().any(|(_, n)| n.label() == Some("Row 11")));
        let scrolled = ids.handle_action(&mut long, *long_menu_id, Action::ScrollDown, |a| a).unwrap();
        assert!(scrolled.consumed && long.top_menu().unwrap().scroll_y > 0.0);

        let mut cascade: PopupStack<&str, u32> = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        cascade.set_viewport(Rect::new(0.0, 0.0, 800.0, 600.0));
        cascade.set_reduced_motion(true);
        let mut blur = PopupItemSpec::command("Blur", None);
        blur.has_submenu = true;
        blur.submenu = vec![vec![PopupItemSpec::command("Gaussian Blur", Some(99))]];
        let save = PopupItemSpec::command("Save", Some(5));
        cascade.open_menu("root", "Root".into(), vec![vec![blur, save]], Rect::new(40.0, 20.0, 60.0, 24.0), &style, 100);
        assert!(cascade.open_submenu_with_mode(0, true, true));
        assert_eq!(cascade.depth(), 2);
        let cascade_tree = ids.tree(&cascade, ids.root, |row| format!("item-{}", row.label.to_lowercase())).unwrap();
        let root_node = &cascade_tree.nodes.iter().find(|(id, _)| *id == ids.root).unwrap().1;
        let root_menus: Vec<NodeId> = root_node
            .children()
            .iter()
            .copied()
            .filter(|cid| cascade_tree.nodes.iter().any(|(id, n)| id == cid && n.role() == Role::Menu))
            .collect();
        assert_eq!(root_menus.len(), 2, "open submenu pane must sit as a sibling under root");
        let cascade_exposed = ios_exposed_nodes(&cascade_tree);
        let cascade_labels: Vec<&str> = cascade_exposed.iter().filter_map(|(_, n)| n.label()).collect();
        assert!(
            cascade_labels.contains(&"Blur") && cascade_labels.contains(&"Save") && cascade_labels.contains(&"Gaussian Blur"),
            "cascade exposed={cascade_labels:?}"
        );
        let (opener_id, opener_node) = cascade_exposed.iter().find(|(_, n)| n.label() == Some("Blur")).copied().unwrap();
        assert!(opener_node.children().is_empty(), "actionable MenuItem opener must not nest submenu children");
        assert_eq!(opener_node.is_expanded(), Some(true));
        assert!(opener_node.supports_action(Action::Collapse));
        assert!(ids.handle_action(&mut cascade, opener_id, Action::Collapse, |a| a).unwrap().consumed);
        assert_eq!(cascade.depth(), 1);
        assert!(ids.handle_action(&mut cascade, opener_id, Action::Expand, |a| a).unwrap().consumed);
        assert_eq!(cascade.depth(), 2);
        let reopened = ids.tree(&cascade, ids.root, |row| format!("item-{}", row.label.to_lowercase())).unwrap();
        let (child_id, child_node) = ios_exposed_nodes(&reopened)
            .into_iter()
            .find(|(_, n)| n.label() == Some("Gaussian Blur"))
            .expect("reopened submenu item exposed");
        assert!(child_node.supports_action(Action::Click));
        let sub_act = ids.handle_action(&mut cascade, child_id, Action::Click, |a| a).unwrap();
        assert_eq!(sub_act.intents_iter().copied().collect::<Vec<_>>(), vec![99]);
    }

    fn picture_menu(above: bool, width: f32) -> (PopupStack<(), u32>, MenuStyle) {
        let style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let items = (0..5).map(|n| PopupItemSpec {
            detail: (!above).then(|| if n == 0 { "Short".into() } else { "Keeps paint only where both tips touch the paper ".repeat(4) }),
            picture: Some(PopupPicture { key: u64::from(n), texture: None, uv: [0., 0., 1., 1.], size: [84., 42.], above }),
            ..PopupItemSpec::command(format!("Mode {n}"), Some(n))
        }).collect();
        let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
        stack.set_viewport(Rect::new(0., 0., width, 900.));
        stack.open_menu((), "Mode".into(), vec![items], Rect::new(0., 0., 20., 20.), &style, 1);
        (stack, style)
    }

    #[test]
    fn pictures_above_their_names_make_a_two_column_menu_that_all_arrow_keys_walk() {
        for width in [600., 150.] {
            let (mut stack, style) = picture_menu(true, width);
            let menu = stack.root_menu().unwrap();
            let rects: Vec<_> = menu.items.iter().map(|item| item.rect).collect();
            assert!(rects[0].y == rects[1].y && rects[1].x >= rects[0].max_x() && rects[2].x == rects[0].x && rects[2].y >= rects[0].max_y());
            assert!(rects.iter().all(|rect| rect.max_x() <= menu.logical_size[0] as f32 && rect.width > 0.));
            let mut press = |keysym, now| {
                stack.handle_menu_key(&KeyPress { keysym, utf8: String::new(), modifiers: KeyModifiers::default() }, &style, Rect::new(0., 0., width, 900.), now);
                stack.highlighted_item()
            };
            let walked: Vec<_> = [KEYSYM_DOWN, KEYSYM_RIGHT, KEYSYM_RIGHT, KEYSYM_DOWN, KEYSYM_DOWN, KEYSYM_LEFT, KEYSYM_DOWN, KEYSYM_DOWN, KEYSYM_RIGHT, KEYSYM_UP]
                .into_iter().enumerate().map(|(n, key)| press(key, n as u64 + 2)).collect();
            assert_eq!(walked, [0, 1, 1, 3, 1, 0, 2, 4, 4, 2].map(Some));
        }
    }

    #[test]
    fn a_picture_row_is_as_tall_as_its_text_and_takes_its_image_when_it_loads() {
        let (mut stack, _) = picture_menu(false, 300.);
        let heights: Vec<_> = stack.root_menu().unwrap().items.iter().map(|item| item.rect.height).collect();
        assert_eq!(heights[0], 42. + PICTURE_ROW_PAD);
        assert!(heights[1] > heights[0] && heights[2] == heights[1]);
        stack.fill_pictures(|key| (key == 2).then_some(77));
        stack.fill_pictures(|_| None);
        let textures: Vec<_> = stack.root_menu().unwrap().items.iter().map(|item| item.picture.unwrap().texture).collect();
        assert_eq!(textures, [None, None, Some(77), None, None]);
    }

    #[test]
    fn tall_command_menus_open_at_top_while_choice_lists_reveal_their_choice() {
        let style = DefaultTheme::dark().menu_style(DefaultClass, SurfaceTone::Opaque, Interaction::NONE);
        let viewport = Rect::new(0., 0., 360., 220.);
        let anchor = Rect::new(20., 10., 40., 24.);
        let open = |sections: Vec<Vec<PopupItemSpec<usize>>>| {
            let mut stack = PopupStack::new(ctk_scene::CornerCurve::SQUIRCLE);
            stack.set_viewport(viewport);
            stack.open_menu((), "Menu".into(), sections, anchor, &style, 1);
            stack
        };
        let row_visible = |pane: &PopupModel<(), usize>, index: usize| {
            let view = pane.row_viewport();
            let row = pane.items[index].rect.translate(0., -pane.scroll_y);
            row.y >= view.y - 0.5 && row.max_y() <= view.max_y() + 0.5
        };

        let commands: Vec<_> = (0..18).map(|i| PopupItemSpec::command(format!("Command {i}"), Some(i))).collect();
        let mut toggle = PopupItemSpec::command("Show canvas action bar", Some(18));
        toggle.selected = Some(ChoiceIndicator::Check(true));
        let cmd_stack = open(vec![commands.clone(), vec![toggle]]);
        let cmd_pane = cmd_stack.root_menu().unwrap();
        assert!(cmd_pane.logical_size[1] < cmd_pane.natural_size[1]);
        assert_eq!(cmd_pane.scroll_y, 0.0);
        assert!(row_visible(cmd_pane, 0));
        assert_eq!(cmd_stack.highlighted_item(), Some(18));

        let trailing_radio: Vec<_> = (0..3).map(|i| PopupItemSpec {
            selected: Some(ChoiceIndicator::Radio(i == 2)),
            ..PopupItemSpec::command(format!("Size {i}"), Some(18 + i))
        }).collect();
        let mixed_stack = open(vec![commands, trailing_radio]);
        let mixed_pane = mixed_stack.root_menu().unwrap();
        assert_eq!(mixed_pane.scroll_y, 0.0);
        assert!(row_visible(mixed_pane, 0));

        let choices: Vec<_> = (0..18).map(|i| PopupItemSpec {
            selected: Some(ChoiceIndicator::Radio(i == 16)),
            ..PopupItemSpec::command(format!("Choice {i}"), Some(i))
        }).collect();
        let choice_stack = open(vec![choices, vec![PopupItemSpec::command("More settings", Some(18))]]);
        let choice_pane = choice_stack.root_menu().unwrap();
        assert!(choice_pane.logical_size[1] < choice_pane.natural_size[1]);
        assert!(choice_pane.scroll_y > 0.0);
        assert!(row_visible(choice_pane, 16));
        assert_eq!(choice_stack.highlighted_item(), Some(16));

        let grouped = vec![
            (0..6).map(|i| PopupItemSpec { selected: Some(ChoiceIndicator::Radio(false)), ..PopupItemSpec::command(format!("Mode {i}"), Some(i)) }).collect(),
            (6..18).map(|i| PopupItemSpec { selected: Some(ChoiceIndicator::Radio(i == 17)), ..PopupItemSpec::command(format!("Mode {i}"), Some(i)) }).collect(),
        ];
        let grouped_stack = open(grouped);
        let grouped_pane = grouped_stack.root_menu().unwrap();
        assert!(grouped_pane.scroll_y > 0.0);
        assert!(row_visible(grouped_pane, 17));
    }
}
