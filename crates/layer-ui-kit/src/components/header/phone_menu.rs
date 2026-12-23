use super::*;
use super::ids::{DRAWING_WORKSPACE_ROOT_NODE_ID, phone_sheet_grip_node_id};
use super::mounted::{ChromeControl, ChromeMount};
use accesskit::{Node, NodeId, Role};
use ctk::a11y::{ak_rect, container_node};
use ctk::paint::ButtonParent;
use ctk::{
    ChoiceIndicator, DialogScrollArea, InlineMenu, LocalHit, MenuStyle, MountId, PartTable,
    PopupItemSpec, ScrollView, StableTransformPool,
};
use ctk_scene::{IconId, TransformId};
use layer_ui::{CanvasBarMenuId, CanvasBarView, PhoneMenuPageView, PhoneMenuRoute, PhoneMenuView};
use crate::components::controls::paint_separator;
use crate::components::header::{PhoneFooterTarget, canvas_bar_has_footer_controls};
use crate::components::phone_sheet::{
    EDGE_SHEET_FILTER_FOOTER_HEIGHT, EdgeSheetSample, mount_edge_sheet_filter_footer_controls,
    paint_edge_sheet, phone_sheet_grip_a11y_node,
};
use crate::components::surface::header_pill;
use crate::{CapyMenu, CapySeparator};

pub const PHONE_MENU_NODE_ID: NodeId = NodeId(80_650);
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

pub fn phone_menu_parts(view: &PhoneMenuView, route: &PhoneMenuRoute) -> Vec<PhoneMenuPart> {
    page(view, route).map(|page| page_rows(view, page).1).unwrap_or_default()
}

pub fn phone_menu_style(theme: &CapyTheme) -> MenuStyle { theme.popup_menu_style(CapyMenu::Phone, None) }

#[allow(clippy::too_many_arguments)]
fn paint_menu_switcher<O: Copy + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    theme: &CapyTheme,
    controls: &mut ChromeMount<O, PhoneMenuPart>,
    owner: O,
    children: &mut Vec<NodeId>,
    switcher: &layer_ui::PhoneMenuSwitcher,
    row: Rect,
) {
    let m = &theme.metrics;
    let state = controls.button(PhoneMenuPart::Switcher, true).bind(out, owner, row, ButtonParent::Children(children), || {
        let mut node = Node::new(Role::MenuItem);
        node.set_label(switcher.label.as_str());
        node.set_bounds(ak_rect(row));
        node
    });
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
        controls.button(part, true).bind(out, owner, rect, ButtonParent::Children(children), || node)
    });
}

fn place_page(
    view: &PhoneMenuView,
    page: &PhoneMenuPageView,
    origin: [f32; 2],
    width: Option<f32>,
    style: &MenuStyle,
) -> (InlineMenu<()>, Vec<PhoneMenuPart>) {
    let (sections, parts) = page_rows(view, page);
    let mut menu = InlineMenu::place(sections, origin, width, style);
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
    (menu, parts)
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

pub struct PhoneMenuContent<'a, K> {
    pub view: &'a PhoneMenuView,
    pub sheet: EdgeSheetSample,
    pub sheet_transform: Option<TransformId>,
    pub filter_footer: Option<&'a CanvasBarView>,
    pub open_footer_menu: Option<CanvasBarMenuId>,
    pub route: &'a PhoneMenuRoute,
    pub page: ctk::DialogPage,
    pub page_swipe: ctk::PageSwipe,
    pub rtl: bool,
    pub page_key: fn(u64) -> K,
    pub close_width: f32,
    pub close_label: &'a str,
    pub viewport: [f32; 2],
    pub scroll: &'a ScrollView,
    pub scrollbars: &'a ctk::ScrollbarReveal,
    pub pool: &'a StableTransformPool<K>,
    pub scroll_key: K,
}

pub fn mount_phone_menu<O: Copy + Eq + std::hash::Hash, K: Clone + Eq + std::hash::Hash>(
    out: &mut PaintCtx<'_, LocalHit, O>,
    owner: O,
    mount: MountId,
    theme: &CapyTheme,
    content: &PhoneMenuContent<'_, K>,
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

    let initial = page(content.view, content.route)
        .and_then(|current| {
            let (sections, parts) = page_rows(content.view, current);
            sections
                .into_iter()
                .flatten()
                .zip(parts)
                .find(|(spec, part)| !spec.heading && spec.enabled && *part != PhoneMenuPart::Back)
                .map(|(_, part)| part)
        })
        .unwrap_or(PhoneMenuPart::Strip(0))
        .node();

    out.with_modal_focus(ctk::ModalFocus { scope: ctk::FocusScopeId::modal(PHONE_MENU_NODE_ID), initial }, |out| {
        let style = phone_menu_style(theme);
        let page_hit = controls.hit(PhoneMenuPart::Page);
        let local_rect = if content.sheet_transform.is_some() {
            sample.open_rect
        } else {
            surface_rect
        };

        paint_edge_sheet(
            out,
            theme,
            &sample,
            content.sheet_transform,
            GlassMode::CanvasBlur,
            |out, layout| {
                out.hit_unconditional(local_rect, page_hit);

                let list = layout.content_rect;
                if let Some(current) = page(content.view, content.route) && !list.is_empty() {
                    let (mut menu, mut parts) = place_page(
                        content.view,
                        current,
                        [list.x, list.y + style.pad_y],
                        Some(list.width),
                        &style,
                    );
                    let switcher_row = parts
                        .iter()
                        .position(|part| *part == PhoneMenuPart::Switcher)
                        .map(|index| {
                            parts.remove(index);
                            menu.rows.remove(index)
                        });
                    let area = DialogScrollArea {
                        pool: content.pool,
                        key: content.scroll_key.clone(),
                        class: crate::CapyClass,
                        viewport: list,
                        content_height: menu.size.height + 2. * style.pad_y,
                        scrollbars: content.scrollbars,
                    };
                    let stack = ctk::PageStack {
                        stack: hash_key("phone-menu-pages"),
                        page: content.page,
                        swipe: content.page_swipe.with_rtl(content.rtl),
                        look: ctk::StackLook::Slide { vertical: false, radii: Radii::ZERO },
                        pool: content.pool,
                        key: content.page_key,
                    };
                    stack.paint(out, &theme.metrics.motion, list, |out, _| {
                        content.scroll.paint(out, theme, area, page_hit, |out, _| {
                            let mut states = vec![
                                Interaction::default();
                                menu.rows.iter().map(|row| row.index + 1).max().unwrap_or(0)
                            ];
                            for (row, &part) in menu.rows.iter().zip(&parts) {
                                if row.heading {
                                    continue;
                                }
                                let close = match part {
                                    PhoneMenuPart::Row(position) => current
                                        .sections
                                        .get(position[0])
                                        .and_then(|s| s.get(position[1]))
                                        .and_then(|row| row.close.as_ref())
                                        .map(|close| (position, close)),
                                    _ => None,
                                };
                                let width = row.rect.width - close.map_or(0., |_| content.close_width);
                                let rect = Rect::new(row.rect.x, row.rect.y, width.max(0.), row.rect.height);
                                let label = row.label.clone();
                                states[row.index] = controls.button(part, row.enabled).bind(
                                    out,
                                    owner,
                                    rect,
                                    ButtonParent::Children(&mut children),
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
                                if let Some((position, close)) = close {
                                    let target = Rect::new(rect.max_x(), row.rect.y, content.close_width, row.rect.height);
                                    let close_label = close.label.clone();
                                    let state = controls.button(PhoneMenuPart::Close(position), true).bind(
                                        out,
                                        owner,
                                        target,
                                        ButtonParent::Children(&mut children),
                                        || {
                                            ctk::a11y::labeled_button(
                                                format!("phone-menu-close-{}-{}", position[0], position[1]),
                                                close_label,
                                                target,
                                            )
                                        },
                                    );
                                    paint_header_tool_tile(
                                        out,
                                        theme,
                                        &HeaderToolTileSpec {
                                            rect: target,
                                            glyph: ControlGlyph::static_symbol(CLOSE_ICON),
                                            icon_size: theme.metrics.icon.sm,
                                            state,
                                            drawer_source: None,
                                            group_marker_content: None,
                                            on_title_bar: false,
                                        },
                                    );
                                }
                            }
                            menu.paint(out, theme, CapyMenu::Phone, &style, [0.0, 0.0], |index| states[index]);
                            if let (Some(switcher), Some(row)) = (&content.view.switcher, &switcher_row) {
                                paint_menu_switcher(
                                    out,
                                    theme,
                                    &mut controls,
                                    owner,
                                    &mut children,
                                    switcher,
                                    row.rect,
                                );
                            }
                        });
                    });
                }

                if let Some(grip_band) = layout.grip_band_hit(style.pad_y) {
                    let hit = controls.hit(PhoneMenuPart::Grip);
                    out.hit_unconditional(grip_band, hit);
                }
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
                            paint_header_tool_tile(
                                out,
                                theme,
                                &HeaderToolTileSpec {
                                    rect,
                                    glyph: ControlGlyph::Symbol(IconId::intern(item.icon.as_deref().unwrap_or(""))),
                                    icon_size,
                                    state,
                                    drawer_source: None,
                                    group_marker_content: None,
                                    on_title_bar: false,
                                },
                            );
                        }
                    }
                }
            },
        );
    });

    out.set_base_rect(surface_rect, false);
    if out.declares_a11y() && !children.is_empty() {
        out.a11y(Some(DRAWING_WORKSPACE_ROOT_NODE_ID), PHONE_MENU_NODE_ID, || {
            container_node(Role::Menu, "phone-menu", label, ak_rect(surface_rect), children)
        });
    }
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
        sheet_transform: Option<TransformId>,
        filter_footer: Option<&'a CanvasBarView>,
        route: &'a PhoneMenuRoute,
        rtl: bool,
        viewport: [f32; 2],
        scroll: &'a ScrollView,
        scrollbars: &'a ctk::ScrollbarReveal,
        pool: &'a StableTransformPool<u64>,
        scroll_key: u64,
    ) -> PhoneMenuContent<'a, u64> {
        PhoneMenuContent {
            view,
            sheet,
            sheet_transform,
            filter_footer,
            open_footer_menu: None,
            route,
            page: ctk::DialogPage {
                key: 1,
                direction: std::cmp::Ordering::Equal,
                transform: TransformId::ROOT,
            },
            page_swipe: ctk::PageSwipe::Rest,
            rtl,
            page_key: |k| k,
            close_width: view.close_width,
            close_label: "Close",
            viewport,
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
        let mount = MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL);
        let content = phone_menu_test_content(
            &view,
            sample,
            Some(sheet_tx),
            Some(&filter_bar),
            &root_route,
            true,
            layout.viewport,
            &scroll,
            &scrollbars,
            &pool,
            10,
        );
        let (parts, commands) = capture_local(layout.viewport, |ctx| {
            mount_phone_menu(ctx, 0, mount, &theme, &content, "Menu")
        });

        assert!(parts.find_hit(mount, |p| *p == PhoneMenuPart::FooterAction(PhoneFooterTarget::Menu(CanvasBarMenuId::Choice("filter-scope")))).is_some());
        assert!(parts.find_hit(mount, |p| *p == PhoneMenuPart::FooterAction(PhoneFooterTarget::Command(CommandId::Crop))).is_some());
        assert!(parts.find_hit(mount, |p| *p == PhoneMenuPart::FooterAction(PhoneFooterTarget::Command(CommandId::DrawingBrush))).is_some());
        assert!(parts.find_hit(mount, |p| *p == PhoneMenuPart::Strip(0)).is_some());
        assert!(parts.find_hit(mount, |p| *p == PhoneMenuPart::Close([usize::MAX, 0])).is_none());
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
            let content = phone_menu_test_content(
                &view,
                sample,
                None,
                None,
                &root_route,
                false,
                layout.viewport,
                &scroll,
                &scrollbars,
                &pool,
                11,
            );
            let mut comps = ctk::Components::new(ctk_scene::CornerCurve::SQUIRCLE);
            let mut parts = None;
            comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, LocalHit, u8>| {
                parts = Some(mount_phone_menu(ctx, 0, mount, &theme, &content, "Menu"));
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
}
