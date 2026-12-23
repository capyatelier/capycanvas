use std::sync::Arc;

use super::*;
use super::ids::{DRAWING_WORKSPACE_ROOT_NODE_ID, phone_sheet_grip_node_id};
use super::mounted::{ChromeControl, ChromeMount};
use accesskit::{Node, NodeId, Role};
use ctk::a11y::{ak_rect, container_node};
use ctk::paint::ButtonParent;
use ctk::{
    ChoiceIndicator, DialogScrollArea, InlineMenu, LocalHit, MenuStyle, MountId, PartTable,
    PopupItemLayout, PopupItemSpec, ScrollView, StableTransformPool,
};
use ctk_scene::{IconId, TransformId};
use layer_ui::{CanvasBarMenuId, CanvasBarView, PhoneMenuClose, PhoneMenuPageView, PhoneMenuRoute, PhoneMenuView};
use crate::components::controls::paint_separator;
use crate::components::header::{PhoneFooterTarget, canvas_bar_has_footer_controls};
use crate::components::phone_sheet::{
    EDGE_SHEET_FILTER_FOOTER_HEIGHT, EdgeSheetSample, MenuSheetSamples,
    mount_edge_sheet_filter_footer_controls, paint_edge_sheet_grip, paint_edge_sheet_shell,
    phone_sheet_grip_a11y_node,
};
use crate::components::surface::header_pill;
use crate::{CapyMenu, CapyMetrics, CapySeparator};

pub const PHONE_MENU_NODE_ID: NodeId = NodeId(80_650);
pub fn phone_menu_pages_stack() -> u64 { hash_key("phone-menu-pages") }
const PHONE_MENU_PART_BASE: u64 = 80_900;
const BACK_ICON: &str = "go-previous-symbolic";
const CLOSE_ICON: &str = "window-close-symbolic";
const SWITCHER_ROW_GAP: f32 = 4.0;
pub const PHONE_MENU_STRIP_HEIGHT: f32 = 52.0;
const PHONE_MENU_STRIP_PAD_X: f32 = 8.0;
const PHONE_MENU_STRIP_PAD_Y: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhoneMenuPart {
    Grip,
    Strip(usize),
    FooterAction(PhoneFooterTarget),
    Back,
    Row([usize; 2]),
    Close([usize; 2]),
    Switcher,
    SwitcherChoice(usize),
    SwitcherOptions,
    Body,
    Page,
    Outside,
}

impl PhoneMenuPart {
    pub fn key(&self) -> u64 { hash_key(("phone-menu", *self)) }
    pub fn node(&self) -> NodeId { ctk::a11y::keyed_node(PHONE_MENU_PART_BASE, self.key()) }
}

impl ChromeControl for PhoneMenuPart {
    fn key(&self) -> u64 { PhoneMenuPart::key(self) }
    fn focus_node(&self) -> Option<NodeId> { Some(self.node()) }
}

pub fn phone_menu_footer_height(view: &PhoneMenuView) -> f32 {
    if view.strip.is_empty() { 0.0 } else { PHONE_MENU_STRIP_HEIGHT }
}

pub fn phone_menu_strip_tooltip(view: &PhoneMenuView, index: usize) -> Option<&str> {
    let item = view.strip.get(index)?;
    item.tooltip
        .as_deref()
        .filter(|tip| !tip.is_empty())
        .or_else(|| (!item.label.is_empty()).then_some(item.label.as_str()))
}

pub fn phone_menu_total_footer_height(
    view: &PhoneMenuView,
    filter_footer: Option<&CanvasBarView>,
) -> f32 {
    let strip_h = phone_menu_footer_height(view);
    let filter_h = filter_footer
        .filter(|bar| canvas_bar_has_footer_controls(bar))
        .map_or(0.0, |_| EDGE_SHEET_FILTER_FOOTER_HEIGHT);
    strip_h + filter_h
}

pub fn phone_menu_style(theme: &CapyTheme) -> MenuStyle { theme.popup_menu_style(CapyMenu::Phone, None) }

type RowClose<'a> = ([usize; 2], &'a PhoneMenuClose, Rect);

fn split_row_close(part: PhoneMenuPart, row: Rect, current: &PhoneMenuPageView, close_width: f32) -> (Rect, Option<RowClose<'_>>) {
    let close = match part {
        PhoneMenuPart::Row(pos) => current.sections.get(pos[0]).and_then(|s| s.get(pos[1])).and_then(|r| r.close.as_ref()).map(|close| (pos, close)),
        _ => None,
    };
    let rect = Rect::new(row.x, row.y, (row.width - close.map_or(0.0, |_| close_width)).max(0.0), row.height);
    (rect, close.map(|(pos, close)| (pos, close, Rect::new(rect.max_x(), row.y, close_width, row.height))))
}

pub struct PlacedPhoneMenuPage {
    menu: InlineMenu<()>,
    parts: Vec<PhoneMenuPart>,
    nav_parts: Vec<PhoneMenuPart>,
    switcher_row: Option<PopupItemLayout<()>>,
    initial_focus: NodeId,
    content_height: f32,
    content_key: u64,
}

impl PlacedPhoneMenuPage {
    pub fn content_height(&self) -> f32 { self.content_height }
    pub fn content_key(&self) -> u64 { self.content_key }
    pub fn initial_focus(&self) -> NodeId { self.initial_focus }
    pub fn nav_parts(&self) -> &[PhoneMenuPart] { &self.nav_parts }

    pub fn focus_rect(&self, node: NodeId, current: &PhoneMenuPageView, close_width: f32) -> Option<Rect> {
        if let Some(row) = &self.switcher_row && PhoneMenuPart::Switcher.node() == node { return Some(row.rect); }
        self.menu.rows.iter().zip(&self.parts).filter(|(r, _)| !r.heading).find_map(|(r, &part)| {
            let (rect, close) = split_row_close(part, r.rect, current, close_width);
            if part.node() == node { Some(rect) } else { close.filter(|(pos, ..)| PhoneMenuPart::Close(*pos).node() == node).map(|(.., target)| target) }
        })
    }

    fn build(view: &PhoneMenuView, current: &PhoneMenuPageView, width: f32, style: &MenuStyle, content_key: u64) -> Self {
        #[cfg(any(test, feature = "test-support"))]
        MENU_PAGE_PLACEMENTS.with(|count| {
            if let Some(n) = count.get() {
                count.set(Some(n + 1));
            }
        });
        let (sections, mut parts) = page_rows(view, current);
        let nav_parts = parts.clone();
        let initial_focus = sections
            .iter()
            .flatten()
            .zip(parts.iter().copied())
            .find(|(spec, part)| !spec.heading && spec.enabled && *part != PhoneMenuPart::Back)
            .map(|(_, part)| part)
            .unwrap_or(PhoneMenuPart::Strip(0))
            .node();
        let mut menu = InlineMenu::place(sections, [0.0, style.pad_y], Some(width), style);
        if let Some(index) = parts.iter().position(|part| *part == PhoneMenuPart::Switcher) {
            let below = menu.rows[index].rect.max_y();
            for rect in menu
                .rows
                .iter_mut()
                .map(|row| &mut row.rect)
                .chain(&mut menu.separators)
                .filter(|rect| rect.y >= below)
            {
                rect.y += SWITCHER_ROW_GAP;
            }
            menu.size.height += SWITCHER_ROW_GAP;
        }
        let content_height = menu.size.height + 2.0 * style.pad_y;
        let switcher_row = parts
            .iter()
            .position(|part| *part == PhoneMenuPart::Switcher)
            .map(|index| {
                parts.remove(index);
                menu.rows.remove(index)
            });
        Self { menu, parts, nav_parts, switcher_row, initial_focus, content_height, content_key }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PhoneMenuPageKey { content_hash: u64, width_bits: u32, metrics_hash: u64 }

#[derive(Default)]
pub struct PhoneMenuPageCache {
    entries: Vec<(PhoneMenuPageKey, Arc<PlacedPhoneMenuPage>)>,
}

impl PhoneMenuPageCache {
    const MAX_ENTRIES: usize = 8;

    fn metrics_hash(s: &MenuStyle) -> u64 {
        hash_key([
            s.pad_x, s.pad_y, s.row_height, s.separator_height, s.item_pad_x, s.shortcut_gap,
            s.gutter_gap, s.icon_size, s.min_width, s.max_width, s.text.size, s.text.line_height, s.text.weight,
        ].map(f32::to_bits))
    }

    fn content_hash(view: &PhoneMenuView, current: &PhoneMenuPageView) -> u64 {
        let mut h = hash_key((
            current.id.name(), current.parent.as_ref().map(PhoneMenuRoute::name),
            current.title.as_str(), current.checks,
            current.parent.is_none().then(|| view.switcher.as_ref().map(|s| s.label.as_str())),
        ));
        for (s, section) in current.sections.iter().enumerate() {
            h = hash_key((h, s, section.len()));
            for (i, r) in section.iter().enumerate() {
                h = hash_key((h, i, r.label.as_str(), r.icon.as_deref(), r.selected, r.enabled, r.hint.as_str(), r.count.as_str(), r.is_heading, r.target.is_some()));
            }
        }
        h
    }

    pub fn place(&mut self, view: &PhoneMenuView, route: &PhoneMenuRoute, width: f32, metrics: &CapyMetrics) -> Option<Arc<PlacedPhoneMenuPage>> {
        if width <= 0.0 { return None; }
        let style = metrics.phone_menu_layout_style();
        let current = page(view, route)?;
        let key = PhoneMenuPageKey { content_hash: Self::content_hash(view, current), width_bits: width.to_bits(), metrics_hash: Self::metrics_hash(&style) };
        if let Some((_, cached)) = self.entries.iter().find(|(k, _)| *k == key) { return Some(cached.clone()); }
        let placed = Arc::new(PlacedPhoneMenuPage::build(view, current, width, &style, key.content_hash));
        if self.entries.len() >= Self::MAX_ENTRIES { self.entries.remove(0); }
        self.entries.push((key, placed.clone()));
        Some(placed)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn natural_height(&mut self, view: &PhoneMenuView, route: &PhoneMenuRoute, sheet_width: f32, padding: [f32; 4], footer_height: f32, metrics: &CapyMetrics) -> Option<f32> {
        let inner_w = (sheet_width - padding[0].max(0.0) - padding[2].max(0.0)).max(0.0);
        let placed = self.place(view, route, inner_w, metrics)?;
        Some((placed.content_height + footer_height.max(0.0) + padding[1].max(0.0) + padding[3].max(0.0)).ceil())
    }
}

#[cfg(any(test, feature = "test-support"))]
thread_local! { static MENU_PAGE_PLACEMENTS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) }; }

#[cfg(any(test, feature = "test-support"))]
pub fn capture_phone_menu_page_placements<T>(f: impl FnOnce() -> T) -> (T, usize) {
    MENU_PAGE_PLACEMENTS.set(Some(0));
    (f(), MENU_PAGE_PLACEMENTS.take().unwrap_or(0))
}

#[allow(clippy::too_many_arguments)]
fn paint_menu_switcher<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    theme: &CapyTheme,
    controls: &mut ChromeMount<O, PhoneMenuPart>,
    owner: O,
    focus_owner: O,
    switcher: &layer_ui::PhoneMenuSwitcher,
    row: Rect,
) {
    let m = &theme.metrics;
    let state = controls.button(PhoneMenuPart::Switcher, true).bind_with_focus_owner(
        out, owner, focus_owner, row, ButtonParent::Node(PHONE_MENU_NODE_ID), || {
            let mut node = Node::new(Role::MenuItem);
            node.set_label(switcher.label.as_str());
            node.set_bounds(ak_rect(row));
            node
        },
    );
    let style = ctk::MenuCatalog::menu_style(theme, CapyMenu::Phone, out.tone, state);
    let arrow = Rect::new(
        row.max_x() - style.item_pad_x - style.icon_size,
        row.y + (row.height - style.icon_size) * 0.5,
        style.icon_size,
        style.icon_size,
    );
    out.declare(arrow).icon(style.submenu_icon, style.submenu_color, None).finish();
    let choices: Vec<_> = switcher
        .choices
        .iter()
        .enumerate()
        .map(|(index, choice)| layer_ui::WorkspaceChoice { id: index.to_string(), name: choice.label.clone() })
        .collect();
    let width = header_workspace_switcher_width(
        choices.iter().map(|choice| header_workspace_item_width(&choice.name, m)),
        true,
        m,
    )
    .min(row.width - 2.0 * m.form.phone_switcher_pad);
    let height = (m.control_height + 2. * m.spacing.pad_compact).min(row.height);
    let well = Rect::new(row.x + (row.width - width) * 0.5, row.y + (row.height - height) * 0.5, width, height);
    let well_radius = height * 0.5;
    header_pill(out, theme, CapySurface::MenuWorkspaces, well, Radii::uniform(well_radius));
    let active_idx = switcher.choices.iter().position(|choice| choice.selected == Some(true));
    let spec = WorkspaceSwitcherSpec {
        rect: well,
        compact: false,
        choices: &choices,
        active_idx,
        ready: true,
        fallback_title: &switcher.label,
        has_options: true,
        inherited_ink: Some(style.text_color),
    };
    paint_workspace_switcher(out, theme, &spec, |out, target, rect| {
        let (part, node) = match target {
            WorkspaceSwitcherTarget::Choice(index) => (
                PhoneMenuPart::SwitcherChoice(index),
                ctk::a11y::toggle_button(
                    format!("phone-menu-switch-{index}"),
                    choices[index].name.as_str(),
                    rect,
                    active_idx == Some(index),
                    true,
                ),
            ),
            _ => (
                PhoneMenuPart::SwitcherOptions,
                ctk::a11y::labeled_button("phone-menu-switcher-options", switcher.options.label.as_str(), rect),
            ),
        };
        controls.button(part, true).bind_with_focus_owner(
            out, owner, focus_owner, rect, ButtonParent::Node(PHONE_MENU_NODE_ID), || node,
        )
    });
}

fn page_rows(view: &PhoneMenuView, page: &PhoneMenuPageView) -> (Vec<Vec<PopupItemSpec<()>>>, Vec<PhoneMenuPart>) {
    let mut sections = Vec::new();
    let mut parts = Vec::new();
    if page.parent.is_some() {
        sections.push(vec![PopupItemSpec {
            icon: Some(IconId::intern(BACK_ICON)),
            ..PopupItemSpec::command(page.title.clone(), None)
        }]);
        parts.push(PhoneMenuPart::Back);
    }
    for (s, section) in page.sections.iter().enumerate() {
        let mut rows = Vec::new();
        if s == 0 && page.parent.is_none() && let Some(switcher) = &view.switcher {
            rows.push(PopupItemSpec { has_submenu: true, ..PopupItemSpec::command(switcher.label.clone(), None) });
            parts.push(PhoneMenuPart::Switcher);
        }
        for (i, row) in section.iter().enumerate().filter(|(_, row)| !row.label.is_empty()) {
            let detail = if row.count.is_empty() { row.hint.clone() } else { row.count.clone() };
            rows.push(PopupItemSpec {
                label: row.label.clone(),
                icon: row.icon.as_deref().filter(|icon| !icon.is_empty()).map(IconId::intern),
                shortcut: (!detail.is_empty()).then_some(detail),
                tooltip: None,
                enabled: row.enabled,
                selected: row.selected.map(ChoiceIndicator::Check),
                heading: row.is_heading,
                keep_open: false,
                has_submenu: row.target.is_some(),
                submenu: Vec::new(),
                action: None,
            });
            parts.push(PhoneMenuPart::Row([s, i]));
        }
        if !rows.is_empty() {
            sections.push(rows);
        }
    }
    (sections, parts)
}

fn page<'a>(view: &'a PhoneMenuView, route: &PhoneMenuRoute) -> Option<&'a PhoneMenuPageView> {
    view.pages.iter().find(|page| page.id == *route)
}

pub struct PhoneMenuShellContent<'a> {
    pub view: &'a PhoneMenuView,
    pub sheet: EdgeSheetSample,
    pub sheet_transform: Option<TransformId>,
    pub filter_footer: Option<&'a CanvasBarView>,
    pub open_footer_menu: Option<CanvasBarMenuId>,
    pub close_label: &'a str,
    pub viewport: [f32; 2],
}

pub struct PhoneMenuFocusContent<'a> {
    pub view: &'a PhoneMenuView,
    pub route: &'a PhoneMenuRoute,
    pub placed: &'a PlacedPhoneMenuPage,
    pub focused: NodeId,
    pub sheet: EdgeSheetSample,
    pub content_transform: TransformId,
    pub list_transform: TransformId,
    pub scroll_transform: TransformId,
    pub content_clip_key: Option<u64>,
    pub close_width: f32,
}

pub fn paint_phone_menu_focus<O>(out: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, c: &PhoneMenuFocusContent<'_>) {
    let Some(row_rect) = page(c.view, c.route).and_then(|p| c.placed.focus_rect(c.focused, p, c.close_width)) else { return };
    let sample = c.sheet.local_untranslated();
    let list = sample.content_rect;
    if list.is_empty() { return; }
    let style = phone_menu_style(theme);
    let fill = theme.palette.view_foreground.with_alpha(theme.palette.view_foreground.0[3] * 0.10);
    let ring = |out: &mut PaintCtx<'_, LocalHit, O>| {
        out.with_transform(c.list_transform, |out| {
            out.with_clip(Rect::new(0.0, 0.0, list.width, list.height), Radii::ZERO, |out| {
                out.with_transform(c.scroll_transform, |out| {
                    out.declare(row_rect).radii(Radii::uniform(style.item_radius)).fill(fill)
                        .focus_ring(theme.focus_ring(Interaction::FOCUS_VISIBLE)).finish();
                });
            });
        });
    };
    let radii = MenuSheetSamples::content_clip_radii(&sample);
    out.with_transform(c.content_transform, |out| match c.content_clip_key {
        Some(key) => out.with_live_clip(key, list, radii, ring),
        None => out.with_clip(list, radii, ring),
    });
}

pub struct PhoneMenuContent<'a, K, O> {
    pub view: &'a PhoneMenuView,
    pub sheet: EdgeSheetSample,
    pub content_transform: Option<TransformId>,
    pub content_clip_key: Option<u64>,
    pub focus_owner: O,
    pub route: &'a PhoneMenuRoute,
    pub page: ctk::DialogPage,
    pub page_clock: ctk::PageSlideClock,
    pub placed: &'a PlacedPhoneMenuPage,
    pub page_swipe: ctk::PageSwipe,
    pub rtl: bool,
    pub page_key: fn(u64) -> K,
    pub close_width: f32,
    pub scroll: &'a ScrollView,
    pub scrollbars: &'a ctk::ScrollbarReveal,
    pub pool: &'a StableTransformPool<K>,
    pub scroll_key: K,
}

pub fn mount_phone_menu_shell<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    content: &PhoneMenuShellContent<'_>,
    label: &str,
) -> PartTable<PhoneMenuPart> {
    let mut controls = ChromeMount::new(owner, mount);
    let mut children = Vec::new();
    let outside = controls.hit(PhoneMenuPart::Outside);
    let screen = Rect::from_size(content.viewport);
    if !screen.is_empty() {
        out.hit_unconditional(screen, outside);
    }

    let filter_bar = content
        .filter_footer
        .filter(|bar| canvas_bar_has_footer_controls(bar));
    let expected_footer_h = phone_menu_total_footer_height(content.view, filter_bar);
    let sample = if expected_footer_h > 0.0
        && (content.sheet.footer_height() - expected_footer_h).abs() > 0.5
    {
        content.sheet.with_footer_height(expected_footer_h)
    } else {
        content.sheet
    };
    let surface_rect = sample.surface_rect();
    if surface_rect.is_empty() {
        return controls.parts;
    }

    let body_hit = controls.hit(PhoneMenuPart::Body);
    paint_edge_sheet_shell(out, theme, &sample, content.sheet_transform, GlassMode::CanvasBlur, |out, rect, layout| {
        if rect.is_empty() {
            return;
        }
        let body_region = out.hit_unconditional_shaped(
            rect,
            ctk_scene::ShapeKind::Squircle,
            layout.outer_radii,
            ctk_scene::CursorIcon::Default,
            body_hit,
        );
        out.with_hit_parent(Some(body_region), |out| {
            if let Some(grip_rect) = layout.grip_hit.filter(|r| !r.is_empty()) {
                    let grip_node = phone_sheet_grip_node_id(PHONE_MENU_NODE_ID);
                    out.a11y(None, grip_node, || {
                        phone_sheet_grip_a11y_node(content.close_label, grip_rect)
                    });
                    children.push(grip_node);
                }
                if let Some(footer) = layout.footer_rect {
                    let mut strip_area = footer;
                    if let Some(bar) = filter_bar {
                        let filter_h = EDGE_SHEET_FILTER_FOOTER_HEIGHT.min(footer.height);
                        let filter_rect = Rect::new(footer.x, footer.y, footer.width, filter_h);
                        mount_edge_sheet_filter_footer_controls(
                            out,
                            owner,
                            theme,
                            filter_rect,
                            bar,
                            content.open_footer_menu,
                            ButtonParent::Children(&mut children),
                            "phone-menu-footer-action",
                            |_, target, _| {
                                let part = PhoneMenuPart::FooterAction(target.footer_target());
                                Some((controls.hit(part), part.node()))
                            },
                        );
                        strip_area = Rect::new(
                            footer.x,
                            footer.y + filter_h,
                            footer.width,
                            (footer.height - filter_h).max(0.0),
                        );
                    }

                    if !content.view.strip.is_empty() && strip_area.height > 0.0 {
                        let sep_h = theme.metrics.spacing.separator;
                        let sep = Rect::new(strip_area.x, strip_area.y, strip_area.width, sep_h);
                        paint_separator(out, theme, sep, CapySeparator::Border);

                        let count = content.view.strip.len();
                        let strip_y = strip_area.y + sep_h + PHONE_MENU_STRIP_PAD_Y;
                        let strip_h = (strip_area.height - sep_h - PHONE_MENU_STRIP_PAD_Y * 2.0).max(0.0);
                        let inner_w = (strip_area.width - PHONE_MENU_STRIP_PAD_X * 2.0).max(0.0);
                        let slot_w = inner_w / count as f32;
                        let side = slot_w.min(strip_h);
                        let icon_size = theme.metrics.icon.lg.min(side * 0.6).max(theme.metrics.icon.md);

                        for (index, item) in content.view.strip.iter().enumerate() {
                            let slot_x = strip_area.x + PHONE_MENU_STRIP_PAD_X + index as f32 * slot_w;
                            let rect = Rect::new(
                                slot_x + (slot_w - side) * 0.5,
                                strip_y + (strip_h - side) * 0.5,
                                side,
                                side,
                            );
                            if rect.is_empty() {
                                continue;
                            }
                            let selected = item.selected == Some(true);
                            let name = format!("phone-menu-strip-{index}");
                            let state = controls
                                .button(PhoneMenuPart::Strip(index), item.enabled)
                                .bind(out, owner, rect, ButtonParent::Children(&mut children), || {
                                    let mut node = if item.selected.is_some() {
                                        ctk::a11y::toggle_button(name, item.label.as_str(), rect, selected, item.enabled)
                                    } else {
                                        let mut node = ctk::a11y::labeled_button(name, item.label.as_str(), rect);
                                        if !item.enabled {
                                            node.set_disabled();
                                        }
                                        node
                                    };
                                    if let Some(tip) = item.tooltip.as_deref().filter(|t| !t.is_empty() && *t != item.label.as_str()) {
                                        node.set_description(tip);
                                    }
                                    node
                                })
                                .with(Interaction::SELECTED, selected)
                                .with(Interaction::DISABLED, !item.enabled);
                            TileButton::new(
                                rect,
                                ControlGlyph::Symbol(IconId::intern(item.icon.as_deref().unwrap_or(""))),
                                icon_size,
                                state,
                                TileSurface::Glass { on_title_bar: false },
                            )
                            .paint(out, theme);
                        }
                }
            }
        });
    });

    out.set_base_rect(surface_rect, false);
    if out.declares_a11y() {
        out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), PHONE_MENU_NODE_ID, || {
            container_node(Role::Menu, "phone-menu", label, ak_rect(surface_rect), children)
        });
    }
    controls.parts
}

pub fn mount_phone_menu_content<O: Copy + Eq + std::hash::Hash, K: Clone + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    content: &PhoneMenuContent<'_, K, O>,
) -> PartTable<PhoneMenuPart> {
    let mut controls = ChromeMount::new(owner, mount);
    let sample = if content.content_transform.is_some() {
        content.sheet.local_untranslated()
    } else {
        content.sheet
    };
    let Some(current) = page(content.view, content.route) else {
        return controls.parts;
    };
    let style = phone_menu_style(theme);
    let list = sample.content_rect;
    let placed = content.placed;
    let initial = placed.initial_focus();
    let clip_radii = MenuSheetSamples::content_clip_radii(&sample);

    out.with_modal_focus(ctk::ModalFocus { scope: ctk::FocusScopeId::modal(PHONE_MENU_NODE_ID), initial }, |out| {
        let mut paint_inner = |out: &mut PaintCtx<'_, LocalHit, O>| {
            let paint_list = |out: &mut PaintCtx<'_, LocalHit, O>| {
                if list.is_empty() {
                    return;
                }
                let body_hit = controls.hit(PhoneMenuPart::Body);
                let page_hit = controls.hit(PhoneMenuPart::Page);
                let body_region = out.hit_unconditional_shaped(
                    list,
                    ctk_scene::ShapeKind::Squircle,
                    Radii::ZERO,
                    ctk_scene::CursorIcon::Default,
                    body_hit,
                );
                out.with_hit_parent(Some(body_region), |out| {
                    let local_list = Rect::new(0.0, 0.0, list.width, list.height);
                    let area = DialogScrollArea {
                        pool: content.pool,
                        key: content.scroll_key.clone(),
                        class: crate::CapyClass,
                        viewport: local_list,
                        content_height: placed.content_height,
                        scrollbars: content.scrollbars,
                    };
                    let stack = ctk::PageStack {
                        stack: phone_menu_pages_stack(),
                        page: content.page,
                        swipe: content.page_swipe.with_rtl(content.rtl),
                        look: ctk::StackLook::Slide { vertical: false, radii: Radii::ZERO },
                        pool: content.pool,
                        key: content.page_key,
                    };
                    out.with_translated_space(
                        content.pool,
                        (content.page_key)(hash_key("phone-menu-list")),
                        [list.x, list.y],
                        |out| {
                            stack.paint_with_clock(out, &theme.metrics.motion, local_list, content.page_clock, |out, _| {
                                content.scroll.paint(out, theme, area, page_hit, |out, _| {
                                    let mut states = vec![
                                        Interaction::default();
                                        placed.menu.rows.iter().map(|row| row.index + 1).max().unwrap_or(0)
                                    ];
                                    for (row, &part) in placed.menu.rows.iter().zip(&placed.parts) {
                                        if row.heading {
                                            continue;
                                        }
                                        let (rect, close) = split_row_close(part, row.rect, current, content.close_width);
                                        let label = row.label.clone();
                                        states[row.index] = controls.button(part, row.enabled).bind_with_focus_owner(
                                            out,
                                            owner,
                                            content.focus_owner,
                                            rect,
                                            ButtonParent::Node(PHONE_MENU_NODE_ID),
                                            || {
                                                let mut node = Node::new(
                                                    if row.selected.is_some() && !row.has_submenu {
                                                        Role::MenuItemCheckBox
                                                    } else {
                                                        Role::MenuItem
                                                    },
                                                );
                                                node.set_label(label);
                                                node.set_bounds(ak_rect(rect));
                                                node
                                            },
                                        );
                                        if let Some((position, close, target)) = close {
                                            let close_label = close.label.clone();
                                            let state = controls.button(PhoneMenuPart::Close(position), true).bind_with_focus_owner(
                                                out,
                                                owner,
                                                content.focus_owner,
                                                target,
                                                ButtonParent::Node(PHONE_MENU_NODE_ID),
                                                || {
                                                    ctk::a11y::labeled_button(
                                                        format!("phone-menu-close-{}-{}", position[0], position[1]),
                                                        close_label,
                                                        target,
                                                    )
                                                },
                                            );
                                            TileButton::new(
                                                target,
                                                ControlGlyph::static_symbol(CLOSE_ICON),
                                                theme.metrics.icon.sm,
                                                state,
                                                TileSurface::Glass { on_title_bar: false },
                                            )
                                            .paint(out, theme);
                                        }
                                    }
                                    placed.menu.paint(out, theme, CapyMenu::Phone, &style, [0.0, 0.0], |index| states[index]);
                                    if let (Some(switcher), Some(row)) = (&content.view.switcher, &placed.switcher_row) {
                                        paint_menu_switcher(
                                            out,
                                            theme,
                                            &mut controls,
                                            owner,
                                            content.focus_owner,
                                            switcher,
                                            row.rect,
                                        );
                                    }
                                });
                            });
                        },
                    );
                });
            };
            if let Some(clip_key) = content.content_clip_key {
                out.with_live_clip(clip_key, list, clip_radii, paint_list);
            } else {
                out.with_clip(list, clip_radii, paint_list);
            }
            paint_edge_sheet_grip(out, theme, &sample);
            if let Some(grip_band) = sample.grip_band_hit(style.pad_y) {
                let hit = controls.hit(PhoneMenuPart::Grip);
                out.hit_unconditional(grip_band, hit);
            }
        };
        if let Some(tx) = content.content_transform {
            out.with_transform(tx, paint_inner);
        } else {
            paint_inner(out);
        }
    });

    controls.parts
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk_scene::DrawCmd;
    use layer_ui::{
        CanvasBarContext, CanvasBarItem, CanvasBarKind, CanvasBarPlacement, CommandId,
        CommandState, ContextMenuItem, DockLayout, PhoneLayout, PhoneMenuEllipsis, PhoneMenuRow,
        PhoneSheetKind, ToolOption, WorkspacePreset,
    };

    struct Probe<F>(Option<F>);

    impl<F: FnOnce(&mut PaintCtx<'_, LocalHit, u8>)> ctk::Component for Probe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = LocalHit;
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, LocalHit, u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn capture_local<R>(
        size: [f32; 2],
        f: impl FnOnce(&mut PaintCtx<'_, LocalHit, u8>) -> R,
    ) -> (R, Vec<DrawCmd>) {
        let mut out = None;
        let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), size, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        (out.unwrap(), assembly.list.commands)
    }

    fn completion_button(
        id: CommandId,
        icon: &'static str,
        name: &str,
        accent: bool,
    ) -> CanvasBarItem {
        CanvasBarItem {
            option: ToolOption::Action {
                state: CommandState {
                    id,
                    checkable: false,
                    icon: Some(icon),
                    label: Arc::from(name),
                    enabled: true,
                    disabled_reason: None,
                    selected: false,
                    shortcut: String::new(),
                    tooltip: name.to_owned(),
                    bindings: Vec::new(),
                },
                checkable: false,
            },
            label: Arc::from(""),
            accent,
            menu: None,
            icon: Some(icon),
            icon_only: true,
            separated: false,
            setting: None,
        }
    }

    fn phone_menu_test_layout(safe: [f32; 4], touch: [f32; 4]) -> PhoneLayout {
        let dock = DockLayout::default();
        PhoneLayout::resolve(
            &dock,
            WorkspacePreset::Painter,
            [390.0, 844.0],
            safe,
            safe,
            touch,
            [0.0, 0.0],
            [0, 0],
            false,
            false,
        )
        .expect("phone layout")
    }

    fn phone_menu_root_view(
        root_route: &PhoneMenuRoute,
        row_label: &str,
        row_icon: Option<&'static str>,
        strip: Vec<ContextMenuItem>,
        close_width: f32,
    ) -> PhoneMenuView {
        PhoneMenuView {
            pages: vec![PhoneMenuPageView {
                id: root_route.clone(),
                parent: None,
                title: "Menu".to_owned(),
                checks: false,
                sections: vec![vec![PhoneMenuRow {
                    label: row_label.to_owned(),
                    icon: row_icon.map(Arc::from),
                    selected: None,
                    action: None,
                    enabled: true,
                    hint: String::new(),
                    bindings: Vec::new(),
                    is_heading: false,
                    target: None,
                    close: None,
                    count: String::new(),
                    ellipsis: PhoneMenuEllipsis::End,
                }]],
            }],
            switcher: None,
            strip,
            close_width,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn phone_menu_test_content<'a>(
        view: &'a PhoneMenuView,
        sheet: EdgeSheetSample,
        content_transform: Option<TransformId>,
        route: &'a PhoneMenuRoute,
        placed: &'a PlacedPhoneMenuPage,
        rtl: bool,
        scroll: &'a ScrollView,
        scrollbars: &'a ctk::ScrollbarReveal,
        pool: &'a StableTransformPool<u64>,
        scroll_key: u64,
    ) -> PhoneMenuContent<'a, u64, u8> {
        PhoneMenuContent {
            view,
            sheet,
            content_transform,
            content_clip_key: None,
            focus_owner: 0,
            route,
            page: ctk::DialogPage {
                key: 1,
                direction: std::cmp::Ordering::Equal,
                transform: TransformId::ROOT,
            },
            page_clock: ctk::PageSlideClock::Compositor,
            placed,
            page_swipe: ctk::PageSwipe::Rest,
            rtl,
            page_key: |k| k,
            close_width: view.close_width,
            scroll,
            scrollbars,
            pool,
            scroll_key,
        }
    }

    #[test]
    fn phone_menu_stacks_filter_footer_with_typed_actions_and_icons_above_strip_and_safe_padding() {
        let theme = CapyTheme::dark_default();
        let layout = phone_menu_test_layout([0.0, 0.0, 0.0, 34.0], [44.0; 4]);
        let root_route = PhoneMenuRoute::default();
        let view = phone_menu_root_view(
            &root_route,
            "Layers",
            Some("layers"),
            vec![ContextMenuItem {
                page: None,
                icon: Some(Arc::from("settings")),
                label: "Settings".to_owned(),
                tooltip: None,
                selected: None,
                exclusive: false,
                action: None,
                enabled: true,
                hint: String::new(),
                bindings: Vec::new(),
                sections: Vec::new(),
            }],
            40.0,
        );
        let filter_bar = CanvasBarView {
            context: CanvasBarContext { generation: 1, kind: CanvasBarKind::Settings },
            key: None,
            resettable: false,
            label: Some("Gaussian Blur".to_owned()),
            items: vec![CanvasBarItem {
                option: ToolOption::Choice {
                    id: "filter-scope",
                    label: Arc::from("Scope"),
                    segmented: false,
                    labeled: false,
                    columns: None,
                    beside: None,
                    before: None,
                    heading: None,
                    items: vec![layer_ui::ToolSetItem {
                        label: Arc::from("Layer"),
                        icon: "",
                        tooltip: Some(Arc::from("Layer")),
                        selected: true,
                        enabled: true,
                        disabled_reason: None,
                        action: layer_ui::UiAction::Invoke { command: CommandId::DrawingBrush },
                        tap_action: None,
                        preview: None,
                        changed: false,
                    }],
                },
                label: Arc::from("Layer"),
                accent: false,
                menu: None,
                icon: None,
                icon_only: false,
                separated: false,
                setting: None,
            }],
            entries: Vec::new(),
            completion: vec![
                completion_button(CommandId::Crop, "window-close-symbolic", "Cancel", false),
                completion_button(CommandId::DrawingBrush, "object-select-symbolic", "Apply", true),
            ],
            placement: CanvasBarPlacement::BottomEdge,
            anchor: None,
        };

        let total_footer = phone_menu_total_footer_height(&view, Some(&filter_bar));
        assert_eq!(total_footer, PHONE_MENU_STRIP_HEIGHT + EDGE_SHEET_FILTER_FOOTER_HEIGHT);
        let policy = layout.sheet_policy(PhoneSheetKind::Menu, None, false);
        let open_extent = policy.stops[policy.initial_stop];
        let sample = EdgeSheetSample::from_policy(
            layout.viewport,
            &policy,
            open_extent,
            total_footer,
            &theme,
        );

        let scroll = ScrollView::new(ctk::ScrollAreaKey(1));
        let scrollbars = ctk::ScrollbarReveal::default();
        let pool: StableTransformPool<u64> = StableTransformPool::default();
        let sheet_tx = TransformId::press_slot(1);
        let shell_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let body_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let mut cache = PhoneMenuPageCache::default();
        let placed = cache.place(&view, &root_route, sample.content_rect.width, &theme.metrics).expect("placed");
        let shell = PhoneMenuShellContent {
            view: &view,
            sheet: sample,
            sheet_transform: Some(sheet_tx),
            filter_footer: Some(&filter_bar),
            open_footer_menu: None,
            close_label: "Close",
            viewport: layout.viewport,
        };
        let content = phone_menu_test_content(
            &view,
            sample,
            Some(sheet_tx),
            &root_route,
            &placed,
            true,
            &scroll,
            &scrollbars,
            &pool,
            10,
        );
        let ((shell_parts, body_parts), commands) = capture_local(layout.viewport, |ctx| {
            let sp = mount_phone_menu_shell(ctx, 0, shell_mount, &theme, &shell, "Menu");
            let bp = mount_phone_menu_content(ctx, 0, body_mount, &theme, &content);
            (sp, bp)
        });

        assert!(shell_parts.find_hit(shell_mount, |p| *p == PhoneMenuPart::FooterAction(PhoneFooterTarget::Menu(CanvasBarMenuId::Choice("filter-scope")))).is_some());
        assert!(shell_parts.find_hit(shell_mount, |p| *p == PhoneMenuPart::FooterAction(PhoneFooterTarget::Command(CommandId::Crop))).is_some());
        assert!(shell_parts.find_hit(shell_mount, |p| *p == PhoneMenuPart::FooterAction(PhoneFooterTarget::Command(CommandId::DrawingBrush))).is_some());
        assert!(shell_parts.find_hit(shell_mount, |p| *p == PhoneMenuPart::Strip(0)).is_some());
        assert!(body_parts.find_hit(body_mount, |p| *p == PhoneMenuPart::Close([usize::MAX, 0])).is_none());
        let footer = sample.footer_rect.expect("stacked footer");
        assert!(sample.content_rect.max_y() <= footer.y + 0.5);
        assert!(footer.max_y() <= sample.open_rect.max_y() - policy.layout.content_padding[3] + 0.5);
        assert!(commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::Icon { icon, transform, .. } if transform == sheet_tx && icon.as_str() == "window-close-symbolic"
        )));
        assert!(commands.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::Icon { icon, transform, .. } if transform == sheet_tx && icon.as_str() == "object-select-symbolic"
        )));
    }

    #[test]
    fn phone_menu_strip_renders_checked_state_icon_tooltip_and_a11y() {
        let theme = CapyTheme::dark_default();
        let layout = phone_menu_test_layout([0.0; 4], [0.0; 4]);
        let root_route = PhoneMenuRoute::default();
        let policy = layout.sheet_policy(PhoneSheetKind::Menu, None, false);
        let open_extent = policy.stops[policy.initial_stop];
        let scroll = ScrollView::new(ctk::ScrollAreaKey(2));
        let scrollbars = ctk::ScrollbarReveal::default();
        let pool: StableTransformPool<u64> = StableTransformPool::default();

        let render = |checked: bool| {
            let icon = if checked { "layer-fullscreen-exit-symbolic" } else { "layer-fullscreen-enter-symbolic" };
            let view = phone_menu_root_view(
                &root_route,
                "View",
                None,
                vec![ContextMenuItem {
                    page: None,
                    icon: Some(Arc::from(icon)),
                    label: "Full Screen".to_owned(),
                    tooltip: Some(Arc::from("Full Screen")),
                    selected: Some(checked),
                    exclusive: false,
                    action: Some(layer_ui::UiAction::Invoke { command: CommandId::Fullscreen }),
                    enabled: true,
                    hint: String::new(),
                    bindings: Vec::new(),
                    sections: Vec::new(),
                }],
                34.0,
            );
            assert_eq!(phone_menu_strip_tooltip(&view, 0), Some("Full Screen"));
            let sample = EdgeSheetSample::from_policy(
                layout.viewport,
                &policy,
                open_extent,
                phone_menu_footer_height(&view),
                &theme,
            );
            let mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
            let body_mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
            let mut cache = PhoneMenuPageCache::default();
            let placed = cache.place(&view, &root_route, sample.content_rect.width, &theme.metrics).expect("placed");
            let shell = PhoneMenuShellContent {
                view: &view,
                sheet: sample,
                sheet_transform: None,
                filter_footer: None,
                open_footer_menu: None,
                close_label: "Close",
                viewport: layout.viewport,
            };
            let content = phone_menu_test_content(
                &view,
                sample,
                None,
                &root_route,
                &placed,
                false,
                &scroll,
                &scrollbars,
                &pool,
                11,
            );
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            let mut parts = None;
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                parts = Some(mount_phone_menu_shell(ctx, 0, mount, &theme, &shell, "Menu"));
                let _ = mount_phone_menu_content(ctx, 0, body_mount, &theme, &content);
            })));
            let mut assembly = ctk::SceneAssembly::new(ctk_scene::TransformTree::new(), layout.viewport, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
            let mut target = assembly.splice_target();
            comps.build_scene(&(), layout.viewport, 1.0, &mut target);
            let a11y = comps.build_accessibility(
                &(),
                ctk::TreeBuilder::new(DRAWING_WORKSPACE_ROOT_NODE_ID, DRAWING_WORKSPACE_ROOT_NODE_ID),
                Node::new(Role::Window),
            );
            let strip_node = a11y
                .nodes
                .iter()
                .find_map(|(id, node)| (*id == PhoneMenuPart::Strip(0).node()).then_some(node.clone()))
                .expect("strip button a11y node");
            (parts.unwrap(), assembly.list.commands, strip_node, mount)
        };

        let (off_parts, off_cmds, off_node, off_mount) = render(false);
        let (on_parts, on_cmds, on_node, on_mount) = render(true);

        assert!(off_parts.find_hit(off_mount, |p| *p == PhoneMenuPart::Strip(0)).is_some());
        assert!(on_parts.find_hit(on_mount, |p| *p == PhoneMenuPart::Strip(0)).is_some());
        assert_eq!(off_node.role(), Role::Button);
        assert_eq!(off_node.label(), Some("Full Screen"));
        assert_eq!(off_node.toggled(), Some(accesskit::Toggled::False));
        assert_eq!(on_node.role(), Role::Button);
        assert_eq!(on_node.label(), Some("Full Screen"));
        assert_eq!(on_node.toggled(), Some(accesskit::Toggled::True));

        assert!(off_cmds.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-fullscreen-enter-symbolic"
        )));
        assert!(on_cmds.iter().any(|cmd| matches!(
            *cmd,
            DrawCmd::Icon { icon, .. } if icon.as_str() == "layer-fullscreen-exit-symbolic"
        )));
        let has_selected_fill = |cmds: &[DrawCmd]| {
            cmds.iter().any(|cmd| matches!(
                *cmd,
                DrawCmd::QuadSdf { fill, .. } if fill == theme.palette.header_selection.0
            ))
        };
        assert!(!has_selected_fill(&off_cmds));
        assert!(has_selected_fill(&on_cmds));
    }

    #[test]
    fn phone_menu_layout_style_matches_theme_and_cache_reuses_arc() {
        for theme in [CapyTheme::dark_default().for_phone_sheet(), CapyTheme::light_default().for_phone_sheet()] {
            let from_metrics = theme.metrics.phone_menu_layout_style();
            let from_theme = phone_menu_style(&theme);
            assert_eq!(from_metrics.pad_x, from_theme.pad_x);
            assert_eq!(from_metrics.pad_y, from_theme.pad_y);
            assert_eq!(from_metrics.row_height, from_theme.row_height);
            assert_eq!(from_metrics.separator_height, from_theme.separator_height);
            assert_eq!(from_metrics.item_pad_x, from_theme.item_pad_x);
            assert_eq!(from_metrics.shortcut_gap, from_theme.shortcut_gap);
            assert_eq!(from_metrics.gutter_gap, from_theme.gutter_gap);
            assert_eq!(from_metrics.icon_size, from_theme.icon_size);
            assert_eq!(from_metrics.min_width, from_theme.min_width);
            assert_eq!(from_metrics.max_width, from_theme.max_width);
            assert_eq!(from_metrics.text, from_theme.text);
            assert_eq!(from_metrics.shortcut_text, from_theme.shortcut_text);
            assert!(from_metrics.check_row.is_none() && from_theme.check_row.is_none());
        }
        let route = PhoneMenuRoute::default();
        let mut view = phone_menu_root_view(&route, "Layers", Some("layers"), Vec::new(), 34.0);
        let metrics = crate::CAPY_METRICS.for_phone_sheet();
        let mut cache = PhoneMenuPageCache::default();
        let first = cache.place(&view, &route, 360.0, &metrics).expect("placed page");
        let second = cache.place(&view, &route, 360.0, &metrics).expect("cached hit");
        assert!(Arc::ptr_eq(&first, &second));
        let resized = cache.place(&view, &route, 320.0, &metrics).expect("width change");
        assert!(!Arc::ptr_eq(&first, &resized));
        view.pages[0].sections[0][0].label = "Brushes".to_owned();
        let updated = cache.place(&view, &route, 360.0, &metrics).expect("content change");
        assert!(!Arc::ptr_eq(&first, &updated) && updated.content_key() != first.content_key(), "a changed row places a new page under its own content key");
    }
}
