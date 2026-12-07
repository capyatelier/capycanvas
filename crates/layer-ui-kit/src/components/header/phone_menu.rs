use super::*;
use super::ids::DRAWING_WORKSPACE_ROOT_NODE_ID;
use super::mounted::{ChromeControl, ChromeMount};
use accesskit::{Node, NodeId, Role};
use ctk::a11y::{ak_rect, container_node};
use ctk::paint::ButtonParent;
use ctk::{ChoiceIndicator, DialogScrollArea, ScrollView, InlineMenu, LocalHit, MenuStyle, MountId, PageReveal, PartTable, PopupItemSpec, StableTransformPool};
use ctk_scene::IconId;
use layer_ui::{DrawerPlacement, PhoneLayout, PhoneMenuGeometry, PhoneMenuHit, PhoneMenuPageView, PhoneMenuRoute, PhoneMenuView};
use crate::components::controls::paint_separator;
use crate::components::surface::{DrawerSurfaceGeometry, drawer_surface_clipped, header_pill};
use crate::{CapyMenu, CapySeparator, bounds_to_rect};

pub const PHONE_MENU_NODE_ID: NodeId = NodeId(80_650);
const PHONE_MENU_PART_BASE: u64 = 80_900;
const BACK_ICON: &str = "go-previous-symbolic";
const CLOSE_ICON: &str = "window-close-symbolic";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PhoneMenuPart { Strip(usize), Back, Row([usize; 2]), Close([usize; 2]), Switcher, SwitcherChoice(usize), SwitcherOptions, Page, Outside }

impl PhoneMenuPart {
    pub fn key(&self) -> u64 { hash_key(("phone-menu", *self)) }
    pub fn hit(&self) -> Option<PhoneMenuHit> {
        let position = |p: [usize; 2]| p.map(|v| v as u32);
        Some(match *self {
            Self::Strip(index) => PhoneMenuHit::Strip(index as u32),
            Self::Back => PhoneMenuHit::Back,
            Self::Row(p) => PhoneMenuHit::Row(position(p)),
            Self::Close(p) => PhoneMenuHit::Close(position(p)),
            Self::Switcher => PhoneMenuHit::Switcher,
            Self::SwitcherChoice(index) => PhoneMenuHit::SwitcherChoice(index as u32),
            Self::SwitcherOptions => PhoneMenuHit::SwitcherOptions,
            Self::Page | Self::Outside => return None,
        })
    }
    pub fn node(&self) -> NodeId { ctk::a11y::keyed_node(PHONE_MENU_PART_BASE, self.key()) }
}

#[allow(clippy::too_many_arguments)]
fn paint_menu_switcher<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, theme: &CapyTheme, controls: &mut ChromeMount<O, PhoneMenuPart>, owner: O, children: &mut Vec<NodeId>,
    switcher: &layer_ui::PhoneMenuSwitcher, row: Rect, glass: GlassState, live: bool,
) {
    let m = &theme.metrics;
    let state = if live {
        controls.button(PhoneMenuPart::Switcher, true).bind(out, owner, row, ButtonParent::Children(children), || {
            let mut node = Node::new(Role::MenuItem);
            node.set_label(switcher.label.as_str());
            node.set_bounds(ak_rect(row));
            node
        })
    } else { Interaction::NONE };
    let style = ctk::MenuCatalog::menu_style(theme, CapyMenu::Phone, out.tone, state);
    let arrow = Rect::new(row.max_x() - style.item_pad_x - style.icon_size, row.y + (row.height - style.icon_size) * 0.5, style.icon_size, style.icon_size);
    out.declare(arrow).icon(style.submenu_icon, style.submenu_color, None).finish();
    let choices: Vec<_> = switcher.choices.iter().enumerate().map(|(index, choice)| layer_ui::WorkspaceChoice { id: index.to_string(), name: choice.label.clone() }).collect();
    let width = header_workspace_switcher_width(choices.iter().map(|choice| header_workspace_item_width(&choice.name, m)), true, m).min(row.width - 2.0 * m.form.phone_switcher_pad);
    let height = (m.control_height + 2. * m.spacing.pad_compact).min(row.height);
    let well = Rect::new(row.x + (row.width - width) * 0.5, row.y + (row.height - height) * 0.5, width, height);
    header_pill(out, theme, CapySurface::HeaderWorkspaces, well, Radii::uniform(height * 0.5), glass);
    let active_idx = switcher.choices.iter().position(|choice| choice.selected == Some(true));
    let spec = WorkspaceSwitcherSpec { rect: well, compact: false, choices: &choices, active_idx, ready: true, fallback_title: &switcher.label, has_options: true, inherited_ink: Some(style.text_color) };
    paint_workspace_switcher(out, theme, &spec, |out, target, rect| {
        let (part, node) = match target {
            WorkspaceSwitcherTarget::Choice(index) => (PhoneMenuPart::SwitcherChoice(index), ctk::a11y::toggle_button(format!("phone-menu-switch-{index}"), choices[index].name.as_str(), rect, active_idx == Some(index), true)),
            _ => (PhoneMenuPart::SwitcherOptions, ctk::a11y::labeled_button("phone-menu-switcher-options", switcher.options.label.as_str(), rect)),
        };
        if !live { return Interaction::NONE; }
        controls.button(part, true).bind(out, owner, rect, ButtonParent::Children(children), || node)
    });
}

pub fn phone_menu_parts(view: &PhoneMenuView, route: &PhoneMenuRoute) -> Vec<PhoneMenuPart> {
    page(view, route).map(|page| page_rows(view, page).1).unwrap_or_default()
}

impl ChromeControl for PhoneMenuPart {
    fn key(&self) -> u64 { PhoneMenuPart::key(self) }
    fn focus_node(&self) -> Option<NodeId> { Some(self.node()) }
}

pub fn phone_menu_style(theme: &CapyTheme) -> MenuStyle { theme.popup_menu_style(CapyMenu::Phone, None) }

const SWITCHER_ROW_GAP: f32 = 4.;

fn place_page(view: &PhoneMenuView, page: &PhoneMenuPageView, origin: [f32; 2], width: Option<f32>, style: &MenuStyle) -> (InlineMenu<()>, Vec<PhoneMenuPart>) {
    let (sections, parts) = page_rows(view, page);
    let mut menu = InlineMenu::place(sections, origin, width, style);
    if let Some(index) = parts.iter().position(|part| *part == PhoneMenuPart::Switcher) {
        let below = menu.rows[index].rect.max_y();
        for rect in menu.rows.iter_mut().map(|row| &mut row.rect).chain(&mut menu.separators).filter(|rect| rect.y >= below) {
            rect.y += SWITCHER_ROW_GAP;
        }
        menu.size.height += SWITCHER_ROW_GAP;
    }
    (menu, parts)
}

fn page_rows(view: &PhoneMenuView, page: &PhoneMenuPageView) -> (Vec<Vec<PopupItemSpec<()>>>, Vec<PhoneMenuPart>) {
    let mut sections = Vec::new();
    let mut parts = Vec::new();
    if page.parent.is_some() {
        sections.push(vec![PopupItemSpec { icon: Some(IconId::intern(BACK_ICON)), ..PopupItemSpec::command(page.title.clone(), None) }]);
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
                label: row.label.clone(), icon: row.icon.as_deref().filter(|icon| !icon.is_empty()).map(IconId::intern),
                shortcut: (!detail.is_empty()).then_some(detail), enabled: row.enabled, selected: row.selected.map(ChoiceIndicator::Check),
                heading: row.is_heading, keep_open: false, has_submenu: row.target.is_some(), submenu: Vec::new(), action: None,
            });
            parts.push(PhoneMenuPart::Row([s, i]));
        }
        if !rows.is_empty() { sections.push(rows); }
    }
    (sections, parts)
}

fn page<'a>(view: &'a PhoneMenuView, route: &PhoneMenuRoute) -> Option<&'a PhoneMenuPageView> {
    view.pages.iter().find(|page| page.id == *route)
}

#[derive(Clone, Debug)]
pub struct PhoneMenuFrame { pub placement: DrawerPlacement, pub geometry: PhoneMenuGeometry }

pub fn place_phone_menu(view: &PhoneMenuView, layout: &PhoneLayout, viewport: [f32; 2], theme: &CapyTheme) -> Option<PhoneMenuFrame> {
    let style = phone_menu_style(theme);
    let (root, _) = place_page(view, page(view, &PhoneMenuRoute::default())?, [0., 0.], None, &style);
    let row = style.row_height;
    let width = layout.menu_width(root.size.width, root.size.width, row);
    let placement = layout.menu(viewport, width, root.size.height + 2. * style.pad_y, row)?;
    let geometry = layout.menu_geometry(&placement, row);
    Some(PhoneMenuFrame { placement, geometry })
}

pub struct PhoneMenuContent<'a, K> {
    pub view: &'a PhoneMenuView,
    pub frame: &'a PhoneMenuFrame,
    pub route: &'a PhoneMenuRoute,
    pub page: ctk::DialogPage,
    pub page_swipe: ctk::PageSwipe,
    pub page_key: fn(u64) -> K,
    pub parent: Option<&'a PhoneMenuRoute>,
    pub reveal: f32,
    pub close_width: f32,
    pub viewport: [f32; 2],
    pub capy_hit: Rect,
    pub scroll: &'a ScrollView,
    pub scrollbars: &'a ctk::ScrollbarReveal,
    pub pool: &'a StableTransformPool<K>,
    pub scroll_key: K,
}

pub fn mount_phone_menu<O: Copy + Eq + std::hash::Hash, K: Clone + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>, owner: O, mount: MountId, theme: &CapyTheme, content: &PhoneMenuContent<'_, K>, glass: GlassState, label: &str,
) -> PartTable<PhoneMenuPart> {
    let mut controls = ChromeMount::new(owner, mount);
    let mut children = Vec::new();
    let PhoneMenuFrame { placement, geometry } = content.frame;
    let bounds = bounds_to_rect(placement.bounds);
    let origin = |b: layer_ui::Bounds| bounds_to_rect(b).translate(bounds.x, bounds.y);
    let outside = controls.hit(PhoneMenuPart::Outside);
    let ([width, height], capy) = (content.viewport, content.capy_hit);
    for rect in [Rect::new(0., 0., width, capy.y), Rect::new(0., capy.max_y(), width, height - capy.max_y()),
        Rect::new(0., capy.y, capy.x, capy.height), Rect::new(capy.max_x(), capy.y, width - capy.max_x(), capy.height)] {
        if rect.width > 0. && rect.height > 0. { out.hit_unconditional(rect, outside); }
    }
    let Some(surface) = DrawerSurfaceGeometry::resolve(placement, placement.bounds, &theme.metrics) else { return controls.parts };
    let clip = drawer_surface_clipped(out, theme, &surface, glass, false, false, out.transform);
    let initial = page(content.view, content.route).and_then(|current| {
        let (sections, parts) = page_rows(content.view, current);
        sections.into_iter().flatten().zip(parts).find(|(spec, part)| !spec.heading && spec.enabled && *part != PhoneMenuPart::Back).map(|(_, part)| part)
    }).unwrap_or(PhoneMenuPart::Strip(0)).node();
    out.with_modal_focus(ctk::ModalFocus { scope: ctk::FocusScopeId::modal(PHONE_MENU_NODE_ID), initial }, |out| {
    let style = phone_menu_style(theme);
    let list = origin(geometry.list);
    let page_hit = controls.hit(PhoneMenuPart::Page);
    out.hit_unconditional(bounds, page_hit);
    out.with_clip_id(Some(clip), |out| {
        for (index, (item, button)) in content.view.strip.iter().zip(geometry.buttons).enumerate() {
            let rect = origin(button);
            let selected = item.selected == Some(true);
            let name = format!("phone-menu-strip-{index}");
            let state = controls.button(PhoneMenuPart::Strip(index), item.enabled).bind(out, owner, rect, ButtonParent::Children(&mut children), || {
                if item.selected.is_some() { ctk::a11y::toggle_button(name, item.label.as_str(), rect, selected, item.enabled) }
                else { ctk::a11y::labeled_button(name, item.label.as_str(), rect) }
            }).with(Interaction::SELECTED, selected).with(Interaction::DISABLED, !item.enabled);
            paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
                rect, glyph: ControlGlyph::Symbol(item.icon.as_deref().unwrap_or("")), icon_size: geometry.icon, state,
                drawer_source: None, group_marker_content: None,
            });
        }
        paint_separator(out, theme, origin(geometry.separator), CapySeparator::Border);
        let Some(current) = page(content.view, content.route) else { return };
        let (mut menu, mut parts) = place_page(content.view, current, [list.x, list.y + style.pad_y], Some(list.width), &style);
        let switcher_row = parts.iter().position(|part| *part == PhoneMenuPart::Switcher).map(|index| { parts.remove(index); menu.rows.remove(index) });
        let swiping = content.reveal > 0.;
        let parent = content.parent.and_then(|route| page(content.view, route)).filter(|_| swiping).map(|parent| {
            place_page(content.view, parent, [list.x, list.y + style.pad_y], Some(list.width), &style).0
        });
        let area = DialogScrollArea { pool: content.pool, key: content.scroll_key.clone(), class: crate::CapyClass, viewport: list,
            content_height: menu.size.height + 2. * style.pad_y, scrollbars: content.scrollbars };
        let stack = ctk::PageStack {
            stack: hash_key("phone-menu-pages"), page: content.page, swipe: content.page_swipe, transition: ctk::StackTransition::Slide { vertical: false },
            look: ctk::StackLook { dim: ctk_scene::Color::TRANSPARENT, radius: 0. }, pool: content.pool, key: content.page_key,
        };
        stack.paint(out, &theme.metrics.motion, list, |out, _| PageReveal { progress: content.reveal, rtl: false }.paint(out, list,
            |out| if let Some(parent) = &parent { parent.paint(out, theme, CapyMenu::Phone, &style, [0., 0.], |_| Interaction::NONE) },
            |out, offset| content.scroll.paint(out, theme, area, page_hit, |out, _| {
                let mut states = vec![Interaction::NONE; menu.rows.iter().map(|row| row.index + 1).max().unwrap_or(0)];
                for (row, &part) in menu.rows.iter().zip(&parts) {
                    if row.heading || swiping { continue; }
                    let close = match part {
                        PhoneMenuPart::Row(position) => current.sections.get(position[0]).and_then(|s| s.get(position[1]))
                            .and_then(|row| row.close.as_ref()).map(|close| (position, close)),
                        _ => None,
                    };
                    let width = row.rect.width - close.map_or(0., |_| content.close_width);
                    let rect = Rect::new(row.rect.x, row.rect.y, width.max(0.), row.rect.height);
                    let label = row.label.clone();
                    states[row.index] = controls.button(part, row.enabled).bind(out, owner, rect, ButtonParent::Children(&mut children), || {
                        let mut node = Node::new(if row.selected.is_some() && !row.has_submenu { Role::MenuItemCheckBox } else { Role::MenuItem });
                        node.set_label(label);
                        node.set_bounds(ak_rect(rect));
                        node
                    });
                    if let Some((position, close)) = close {
                        let target = Rect::new(rect.max_x(), row.rect.y, content.close_width, row.rect.height);
                        let close_label = close.label.clone();
                        let state = controls.button(PhoneMenuPart::Close(position), true).bind(out, owner, target, ButtonParent::Children(&mut children),
                            || ctk::a11y::labeled_button(format!("phone-menu-close-{}-{}", position[0], position[1]), close_label, target));
                        paint_header_tool_tile(out, theme, &HeaderToolTileSpec {
                            rect: target, glyph: ControlGlyph::Symbol(CLOSE_ICON), icon_size: theme.metrics.icon.sm, state,
                            drawer_source: None, group_marker_content: None,
                        });
                    }
                }
                menu.paint(out, theme, CapyMenu::Phone, &style, offset, |index| states[index]);
                if let (Some(switcher), Some(row)) = (&content.view.switcher, &switcher_row) {
                    paint_menu_switcher(out, theme, &mut controls, owner, &mut children, switcher, row.rect.translate(offset[0], offset[1]), glass, !swiping);
                }
            })));
    });
    });
    if out.declares_a11y() && !children.is_empty() {
        out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), PHONE_MENU_NODE_ID, || container_node(Role::Menu, "phone-menu", label, ak_rect(bounds), children));
    }
    controls.parts
}
