use accesskit::NodeId;
use ctk::{
    Button, ButtonCatalog, EdgeInsets, Interaction, LocalHit, PaintCtx, WindowControls, WindowControlsCatalog,
};
use ctk_scene::{Rect, TextAlign, TextTruncate};

use crate::components::header::{paint_header_divider, window_control_metrics};
use crate::components::breadcrumb::{
    BREADCRUMB_ELLIPSIS, BreadcrumbTokens, CrumbPlace, breadcrumb_min_width, crumb_target, layout_breadcrumb,
    measure_crumbs, measure_ellipsis, paint_crumb, paint_separator,
};
use crate::metrics::gallery as gm;
use crate::{CapyButton, CapyMenuButton, CapyTheme, CapyWindowControl, GalleryTokens};

use super::{
    GalleryBannerSpec, GalleryImportProgressSpec, GalleryLayoutSpec, GalleryMount, GalleryPart,
    GalleryScreenContent, button_node, menu_button_node,
};

struct ActionChip<'a> {
    part: GalleryPart,
    author_id: &'static str,
    label: &'a str,
    a11y_label: &'a str,
    icon: Option<&'static str>,
    class: CapyButton,
    enabled: bool,
    menu: bool,
}

pub(crate) fn measure_button_width<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    class: CapyButton,
    label: &str,
    has_icon: bool,
    min_width: f32,
) -> f32 {
    let style = theme.button_style(class, ctx.tone, Interaction::NONE);
    let text_w = if label.is_empty() {
        0.0
    } else {
        ctx.measure_text(label, style.text, None).width.ceil()
    };
    let icon_w = match (has_icon, !label.is_empty()) {
        (true, true) => style.icon_size + style.gap,
        (true, false) => style.icon_size,
        (false, _) => 0.0,
    };
    (text_w + icon_w + style.pad_x * 2.0 + 2.0).ceil().max(min_width)
}

fn measure_chip_width<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    theme: &CapyTheme,
    chip: &ActionChip<'_>,
    min_width: f32,
) -> f32 {
    if chip.is_choice() {
        let width = theme.menu_button_natural_width(CapyMenuButton::Secondary, ctx.tone, false, theme.metrics.control_height, |text| ctx.measure_text(chip.label, text, None).width.ceil());
        return width.ceil().max(min_width);
    }
    measure_button_width(ctx, theme, chip.class, chip.label, chip.icon.is_some(), min_width)
}

impl ActionChip<'_> {
    fn is_choice(&self) -> bool {
        self.menu && self.icon.is_none()
    }
}

fn allocate_phone_bar_widths(
    measured: &[f32],
    primary_index: Option<usize>,
    available: f32,
    gap: f32,
    min_width: f32,
) -> Vec<f32> {
    let count = measured.len();
    if count == 0 {
        return Vec::new();
    }
    let total_gap = gap * count.saturating_sub(1) as f32;
    let usable = (available - total_gap).max(min_width);
    if count == 1 {
        return vec![usable];
    }
    let total_measured: f32 = measured.iter().sum();
    if total_measured <= usable {
        let extra = (usable - total_measured) / count as f32;
        return measured.iter().map(|&w| w + extra).collect();
    }
    let mut widths = vec![0.0; count];
    if let Some(primary) = primary_index.filter(|&i| i < count) {
        let others = count - 1;
        let max_primary = (usable - min_width * others as f32).max(min_width);
        let primary_w = measured[primary].min(max_primary);
        widths[primary] = primary_w;
        let remaining = (usable - primary_w).max(0.0);
        let other_sum: f32 = measured
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != primary)
            .map(|(_, &w)| w)
            .sum();
        for (i, &w) in measured.iter().enumerate() {
            if i != primary {
                widths[i] = if other_sum > 0.0 {
                    remaining * (w / other_sum)
                } else {
                    remaining / others as f32
                };
            }
        }
    } else {
        for (i, &w) in measured.iter().enumerate() {
            widths[i] = if total_measured > 0.0 {
                usable * (w / total_measured)
            } else {
                usable / count as f32
            };
        }
    }
    widths
}

fn paint_chip<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    rect: Rect,
    chip: &ActionChip<'_>,
    children: &mut Vec<NodeId>,
) {
    let state = controls.bind_button(
        ctx,
        chip.part,
        rect,
        chip.enabled,
        children,
        || {
            if chip.menu {
                menu_button_node(chip.author_id, chip.a11y_label, rect)
            } else {
                button_node(chip.author_id, chip.a11y_label, rect)
            }
        },
    );
    if chip.is_choice() {
        ctk::MenuButton { class: CapyMenuButton::Secondary, rect, icon: None, label: chip.label, state }.paint(ctx, theme);
        return;
    }
    if let (CapyButton::Header, Some(icon)) = (chip.class, chip.icon) {
        let tile = gm::HEADER_SIZE.tile();
        let visual = Rect::new(rect.x + (rect.width - tile) * 0.5, rect.y + (rect.height - tile) * 0.5, tile, tile);
        Button::new(chip.class, visual).icon(icon).icon_size(theme.metrics.icon.lg).state(state).paint(ctx, theme);
        return;
    }
    let mut button = Button::new(chip.class, rect).state(state);
    button = if chip.label.is_empty() { button.circle() } else { button.label(chip.label) };
    if let Some(icon) = chip.icon {
        button = button.icon(icon);
    }
    button.paint(ctx, theme);
}

fn bar_actions<'a>(content: &'a GalleryScreenContent<'a>) -> Vec<ActionChip<'a>> {
    let mut actions = Vec::new();
    if content.is_trash {
        if let Some(empty_label) = content.empty_trash_label {
            actions.push(ActionChip {
                part: GalleryPart::EmptyTrash,
                author_id: "gallery-empty-trash",
                label: empty_label,
                a11y_label: empty_label,
                icon: None,
                class: CapyButton::SecondaryDestructive,
                enabled: content.empty_trash_enabled,
                menu: false,
            });
        }
        return actions;
    }
    if content.select_mode && content.save_all.is_some() {
        return compact_actions(content, false);
    }
    if content.select_mode {
        if let Some(share_label) = content.share_label {
            actions.push(ActionChip {
                part: GalleryPart::BulkShare,
                author_id: "gallery-bulk-share",
                label: share_label,
                a11y_label: share_label,
                icon: None,
                class: CapyButton::Secondary,
                enabled: content.can_share_selection,
                menu: false,
            });
        }
        actions.push(ActionChip {
            part: GalleryPart::BulkDuplicate,
            author_id: "gallery-bulk-duplicate",
            label: content.duplicate_label,
            a11y_label: content.duplicate_label,
            icon: None,
            class: CapyButton::Secondary,
            enabled: content.can_duplicate_selection,
            menu: false,
        });
        if content.can_stack_selection {
            actions.push(ActionChip {
                part: GalleryPart::BulkStack,
                author_id: "gallery-bulk-stack",
                label: content.stack_label,
                a11y_label: content.stack_label,
                icon: None,
                class: CapyButton::Secondary,
                enabled: content.has_selection,
                menu: false,
            });
        }
        if let Some(move_label) = content.move_to_primary_label
            && content.can_move_selection
        {
            actions.push(ActionChip {
                part: GalleryPart::BulkMoveToPrimary,
                author_id: "gallery-bulk-move-primary",
                label: move_label,
                a11y_label: move_label,
                icon: None,
                class: CapyButton::Secondary,
                enabled: content.has_selection,
                menu: false,
            });
        }
        if let Some(ungroup_label) = content.ungroup_label {
            actions.push(ActionChip {
                part: GalleryPart::BulkUngroup,
                author_id: "gallery-bulk-ungroup",
                label: ungroup_label,
                a11y_label: ungroup_label,
                icon: None,
                class: CapyButton::Secondary,
                enabled: true,
                menu: false,
            });
        }
        actions.push(ActionChip {
            part: GalleryPart::BulkDelete,
            author_id: "gallery-bulk-delete",
            label: content.delete_label,
            a11y_label: content.delete_label,
            icon: None,
            class: CapyButton::SecondaryDestructive,
            enabled: content.has_selection,
            menu: false,
        });
        actions.push(ActionChip {
            part: GalleryPart::SelectAll,
            author_id: "gallery-select-all",
            label: content.select_all_label,
            a11y_label: content.select_all_label,
            icon: None,
            class: CapyButton::Secondary,
            enabled: !content.items.is_empty(),
            menu: false,
        });
        actions.extend(compact_actions(content, false).into_iter().filter(|chip| chip.part == GalleryPart::BulkMore));
        actions.push(ActionChip {
            part: GalleryPart::SelectToggle,
            author_id: "gallery-select-done",
            label: content.done_label,
            a11y_label: content.done_label,
            icon: None,
            class: CapyButton::Suggested,
            enabled: true,
            menu: false,
        });
        return actions;
    }

    if let Some(files_label) = content.files_label {
        actions.push(ActionChip {
            part: GalleryPart::Files,
            author_id: "gallery-files",
            label: files_label,
            a11y_label: files_label,
            icon: None,
            class: CapyButton::Secondary,
            enabled: true,
            menu: true,
        });
    }
    if content.can_select {
        actions.push(ActionChip {
            part: GalleryPart::SelectToggle,
            author_id: "gallery-select",
            label: content.select_label,
            a11y_label: content.select_label,
            icon: None,
            class: CapyButton::Secondary,
            enabled: !content.items.is_empty(),
            menu: false,
        });
    }
    if content.can_import {
        actions.push(ActionChip {
            part: GalleryPart::Import,
            author_id: "gallery-import",
            label: content.import_label,
            a11y_label: content.import_label,
            icon: None,
            class: CapyButton::Secondary,
            enabled: true,
            menu: content.import_menu,
        });
    }
    if content.can_create {
        actions.push(ActionChip {
            part: GalleryPart::NewDrawing,
            author_id: "gallery-new",
            label: content.new_label,
            a11y_label: content.new_drawing_label,
            icon: Some("list-add-symbolic"),
            class: CapyButton::Suggested,
            enabled: true,
            menu: false,
        });
    }
    actions.extend(save_all_chip(content));
    actions
}

fn new_tile<'a>(content: &'a GalleryScreenContent<'a>) -> ActionChip<'a> {
    ActionChip {
        part: GalleryPart::NewDrawing,
        author_id: "gallery-new",
        label: "",
        a11y_label: content.new_drawing_label,
        icon: Some("list-add-symbolic"),
        class: CapyButton::Header,
        enabled: true,
        menu: false,
    }
}

fn save_all_chip<'a>(content: &'a GalleryScreenContent<'a>) -> Option<ActionChip<'a>> {
    content.save_all.map(|(label, enabled)| ActionChip {
        part: GalleryPart::SaveAll,
        author_id: "gallery-save-all",
        label,
        a11y_label: label,
        icon: None,
        class: CapyButton::Suggested,
        enabled,
        menu: false,
    })
}

fn compact_actions<'a>(content: &'a GalleryScreenContent<'a>, shows_save_all: bool) -> Vec<ActionChip<'a>> {
    if content.is_trash {
        return bar_actions(content);
    }
    let mut actions = Vec::new();
    if !content.select_mode {
        if content.can_select {
            actions.push(ActionChip {
                part: GalleryPart::SelectToggle,
                author_id: "gallery-select",
                label: "",
                a11y_label: content.select_label,
                icon: Some("selection-checked-symbolic"),
                class: CapyButton::Ghost,
                enabled: !content.items.is_empty(),
                menu: false,
            });
        }
        if content.can_import || (content.save_all.is_some() && !shows_save_all) {
            actions.push(ActionChip {
                part: GalleryPart::More,
                author_id: "gallery-more",
                label: "",
                a11y_label: content.more_label,
                icon: Some("more-symbolic"),
                class: CapyButton::Ghost,
                enabled: true,
                menu: true,
            });
        }
        actions.extend(save_all_chip(content).filter(|_| shows_save_all));
        if content.can_create {
            actions.push(new_tile(content));
        }
        return actions;
    }
    if content.can_stack_selection {
        actions.push(ActionChip {
            part: GalleryPart::BulkStack,
            author_id: "gallery-bulk-stack",
            label: "",
            a11y_label: content.stack_label,
            icon: Some("folder-symbolic"),
            class: CapyButton::Ghost,
            enabled: content.has_selection,
            menu: false,
        });
    }
    if let Some(share_label) = content.share_label {
        actions.push(ActionChip {
            part: GalleryPart::BulkShare,
            author_id: "gallery-bulk-share",
            label: "",
            a11y_label: share_label,
            icon: Some("layer-share-symbolic"),
            class: CapyButton::Ghost,
            enabled: content.can_share_selection,
            menu: false,
        });
    }
    actions.push(ActionChip {
        part: GalleryPart::BulkDelete,
        author_id: "gallery-bulk-delete",
        label: "",
        a11y_label: content.delete_label,
        icon: Some("user-trash-symbolic"),
        class: CapyButton::GhostDestructive,
        enabled: content.has_selection,
        menu: false,
    });
    actions.push(ActionChip {
        part: GalleryPart::BulkMore,
        author_id: "gallery-bulk-more",
        label: "",
        a11y_label: content.more_label,
        icon: Some("more-symbolic"),
        class: CapyButton::Ghost,
        enabled: true,
        menu: true,
    });
    actions.push(ActionChip {
        part: GalleryPart::SelectToggle,
        author_id: "gallery-select-done",
        label: content.done_label,
        a11y_label: content.done_label,
        icon: None,
        class: CapyButton::Suggested,
        enabled: true,
        menu: false,
    });
    if content.save_all.is_some() {
        actions.retain(|chip| matches!(chip.part, GalleryPart::BulkMore | GalleryPart::SelectToggle));
    }
    actions
}

#[derive(Clone, Copy)]
struct BarRow {
    center_y: f32,
    lead: f32,
    trail: f32,
    rtl: bool,
}

impl BarRow {
    fn at(&self, height: f32) -> f32 {
        self.center_y - height * 0.5
    }

    fn take_lead(&mut self, width: f32, height: f32, gap: f32) -> Rect {
        let rect = if self.rtl {
            Rect::new(self.lead - width, self.at(height), width, height)
        } else {
            Rect::new(self.lead, self.at(height), width, height)
        };
        self.lead += if self.rtl { -(width + gap) } else { width + gap };
        rect
    }

    fn take_trail(&mut self, width: f32, height: f32, gap: f32) -> Rect {
        let rect = if self.rtl {
            Rect::new(self.trail, self.at(height), width, height)
        } else {
            Rect::new(self.trail - width, self.at(height), width, height)
        };
        self.trail += if self.rtl { width + gap } else { -(width + gap) };
        rect
    }

    fn lead_from(&mut self, edge: f32) {
        self.lead = if self.rtl { self.lead.min(edge) } else { self.lead.max(edge) };
    }

    fn inset_trail(&mut self, inset: f32) {
        self.trail += if self.rtl { inset } else { -inset };
    }

    fn free(&self) -> f32 {
        if self.rtl { self.lead - self.trail } else { self.trail - self.lead }
    }

    fn take_actions<'a, T, O>(
        mut self,
        ctx: &mut PaintCtx<'_, T, O>,
        theme: &CapyTheme,
        actions: Vec<ActionChip<'a>>,
        [icon, height]: [f32; 2],
        gap: f32,
    ) -> (Self, Vec<(ActionChip<'a>, Rect)>) {
        let placed = actions
            .into_iter()
            .rev()
            .map(|chip| {
                let [width, height] = if chip.label.is_empty() {
                    [icon; 2]
                } else {
                    [measure_chip_width(ctx, theme, &chip, gm::BAR_BUTTON_MIN_WIDTH), height]
                };
                let rect = self.take_trail(width, height, gap);
                (chip, rect)
            })
            .collect();
        (self, placed)
    }
}

fn paint_actions<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    actions: &[(ActionChip<'_>, Rect)],
    children: &mut Vec<NodeId>,
) -> Vec<(GalleryPart, Rect)> {
    actions
        .iter()
        .map(|(chip, rect)| {
            paint_chip(ctx, controls, theme, *rect, chip, children);
            (chip.part, *rect)
        })
        .collect()
}

pub(crate) fn paint_top_bar<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) -> Vec<(GalleryPart, Rect)> {
    let bar = spec.top_bar;
    let shown = content.chrome_shown();
    let bare = shown < 0.5;
    let inner_top = content.safe_area.top;
    let center_y = inner_top + (bar.height - inner_top).max(0.0) * 0.5;
    if spec.phone {
        if !bare {
            ctx.declare(bar).fill(tokens.bar_fill).finish();
            ctx.declare(Rect::new(bar.x, bar.max_y() - 1.0, bar.width, 1.0))
                .fill(tokens.bar_border)
                .finish();
        }
        return paint_phone_bar(ctx, controls, theme, tokens, spec, content, center_y, children);
    }
    let band = Rect::new(spec.viewport.x, bar.y, spec.viewport.width, bar.height);
    if let Some(strip) = spec.sidebar_strip() {
        ctx.declare(strip).fill(tokens.sidebar_fill).finish();
    }
    if ctx.interactive {
        ctx.window_drag_hit(band, controls.hit(GalleryPart::DragRegion));
    }

    let size = gm::HEADER_SIZE;
    let metrics = window_control_metrics(size);
    let insets = metrics.insets_for(content.chrome, content.window_control_order);
    let safe = [content.safe_area.left, content.safe_area.right];
    let lead_side = usize::from(content.rtl);
    let discs = content.chrome.control_shape == ctk::WindowControlShape::Disc;
    let beside_controls = |side: usize| discs && side != lead_side && insets[side] > 0.0;
    let separator = theme.metrics.spacing.separator;
    let disc = theme
        .window_controls_style(CapyWindowControl::Flat, ctk::WindowControlButton::Minimize, ctk::WindowControlShape::Disc, ctx.tone, Interaction::default())
        .disc(Rect::new(0.0, 0.0, metrics.tile, metrics.tile));
    let divider_gap = metrics.margin + disc.x;
    let reach = |bare: bool| -> [f32; 2] {
        std::array::from_fn(|side| {
            let gap = match (beside_controls(side), bare) {
                (true, true) => metrics.spacing,
                (true, false) => divider_gap * 2.0 + separator - disc.x,
                (false, _) => size.item_gap(),
            };
            (insets[side] + gap).max(safe[side] + size.item_gap())
        })
    };
    let row = |reach: [f32; 2]| {
        let (left, right) = (band.x + reach[0], band.max_x() - reach[1]);
        BarRow { center_y, lead: if content.rtl { right } else { left }, trail: if content.rtl { left } else { right }, rtl: content.rtl }
    };
    let dim = theme.backdrop_content_opacity(ctx, "gallery-bar");
    ctx.with_opacity(dim, |ctx| {
        let mut parts = Vec::new();
        let interactive = ctx.interactive;

        let tile = size.tile();
        let mut bare_row = row(reach(true));
        let capy = bare_row.take_lead(tile, tile, gm::BAR_GAP);
        paint_capy(ctx, controls, theme, capy, capy, content, children);
        parts.push((GalleryPart::Capy, capy));
        if shown < 1.0 && content.can_create {
            ctx.with_opacity(1.0 - shown, |ctx| ctx.with_interactive(interactive && bare, |ctx| {
                let new = bare_row.take_trail(tile, tile, gm::BAR_GAP);
                paint_chip(ctx, controls, theme, new, &new_tile(content), children);
                if bare {
                    parts.push((GalleryPart::NewDrawing, new));
                }
            }));
        }

        if shown > 0.0 {
            ctx.with_opacity(shown, |ctx| ctx.with_interactive(interactive && !bare, |ctx| {
                let reach = reach(false);
                if let Some(side) = (0..2).find(|&side| beside_controls(side)) {
                    let x = if side == 0 { band.x + reach[0] - divider_gap - separator } else { band.max_x() - reach[1] + divider_gap };
                    paint_header_divider(ctx, theme, Rect::new(x, center_y - metrics.tile * 0.5, separator, metrics.tile));
                }
                let mut row = row(reach);
                row.take_lead(tile, tile, gm::BAR_GAP);
                row.lead_from(if content.rtl { bar.max_x() - gm::GRID_PAD_DESKTOP } else { bar.x + gm::GRID_PAD_DESKTOP });
                let crumbs = theme.breadcrumb_tokens();
                let (widths, ellipsis) = (measure_crumbs(ctx, &crumbs, content.path), measure_ellipsis(ctx, &crumbs));
                let needed = match content.selection_count_label {
                    Some(heading) => ctx.measure_text(heading, tokens.heading_style, None).width.ceil(),
                    None => breadcrumb_min_width(&widths, ellipsis),
                };
                let mut place = |actions| row.take_actions(ctx, theme, actions, [tile, gm::BAR_BUTTON_HEIGHT], gm::BAR_GAP);
                let fitting = [bar_actions(content), compact_actions(content, true)].into_iter().map(&mut place).find(|placed| needed <= placed.0.free());
                let (row, actions) = fitting.unwrap_or_else(|| place(compact_actions(content, false)));
                let mut chrome = paint_actions(ctx, controls, theme, &actions, children);
                if let Some(heading) = content.selection_count_label {
                    paint_heading(ctx, tokens, &row, row.lead, row.free(), heading);
                } else {
                    chrome.extend(paint_breadcrumb(ctx, controls, theme, content, &row, &widths, ellipsis, children));
                }
                if !bare {
                    parts.extend(chrome);
                }
            }));
        }

        let wc = WindowControls {
            class_standard: CapyWindowControl::Flat,
            class_close: CapyWindowControl::Flat,
            metrics,
            viewport_width: band.width,
            chrome: content.chrome,
        };
        let labels = content.window_control_labels;
        wc.paint_ordered(ctx, theme, content.window_control_order, |ctx, button, rect| {
            let label = labels.label_for(button, content.chrome.maximized).to_owned();
            parts.push((GalleryPart::WindowControl(button), rect));
            controls.bind_button(ctx, GalleryPart::WindowControl(button), rect, true, children, || {
                ctk::a11y::action_button(label, rect)
            })
        });
        parts
    })
}

fn bind_capy_button<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    hit_rect: Rect,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) -> Interaction {
    controls.bind_button(ctx, GalleryPart::Capy, hit_rect, true, children, || {
        button_node("gallery-capy", content.a11y_root_label, hit_rect)
    })
}

fn place_leading_capy(
    children: &mut [NodeId],
    parts: &mut Vec<(GalleryPart, Rect)>,
    capy_child_slot: usize,
    before: usize,
    hit_rect: Rect,
) {
    let added = children.len().saturating_sub(before);
    if added > 0 {
        children[capy_child_slot..].rotate_right(added);
    }
    parts.insert(0, (GalleryPart::Capy, hit_rect));
}

fn paint_capy<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    hit_rect: Rect,
    visual: Rect,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) {
    let state = bind_capy_button(ctx, controls, hit_rect, content, children);
    Button::new(CapyButton::Header, visual)
        .icon(content.zen_icon)
        .icon_size(gm::HEADER_SIZE.capy_icon() as f32)
        .state(state)
        .paint(ctx, theme);
}

#[allow(clippy::too_many_arguments)]
fn paint_phone_capy_title<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    crumbs: &BreadcrumbTokens,
    hit_rect: Rect,
    icon_visual: Rect,
    title_rect: Rect,
    title: &str,
    rtl: bool,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) {
    let state = bind_capy_button(ctx, controls, hit_rect, content, children);
    let visual = icon_visual.union(Rect::new(title_rect.x, icon_visual.y, title_rect.width, icon_visual.height));
    Button::new(CapyButton::Header, visual)
        .state(state)
        .paint(ctx, theme);
    let style = theme.button_style(CapyButton::Header, ctx.tone, state);
    let icon_size = (gm::HEADER_SIZE.capy_icon() as f32).min(icon_visual.width).min(icon_visual.height);
    ctx.declare(icon_visual)
        .icon(content.zen_icon, style.icon_color, Some(icon_size))
        .finish();
    paint_folder_title(ctx, crumbs, title_rect, title, rtl);
}

fn paint_heading<T, O>(ctx: &mut PaintCtx<'_, T, O>, tokens: &GalleryTokens, row: &BarRow, start: f32, width: f32, heading: &str) {
    if width <= 0.0 {
        return;
    }
    let x = if row.rtl { start - width } else { start };
    let rect = Rect::new(x, row.at(tokens.heading_style.line_height), width, tokens.heading_style.line_height);
    let align = if row.rtl { TextAlign::End } else { TextAlign::Start };
    ctx.declare(rect)
        .text(heading, tokens.heading_style, tokens.title_color, align)
        .max_lines(Some(1))
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

#[allow(clippy::too_many_arguments)]
fn paint_breadcrumb<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    content: &GalleryScreenContent<'_>,
    row: &BarRow,
    widths: &[f32],
    ellipsis: f32,
    children: &mut Vec<NodeId>,
) -> Vec<(GalleryPart, Rect)> {
    let tokens = theme.breadcrumb_tokens();
    let places = layout_breadcrumb(widths, ellipsis, row.lead, row.free(), row.at(gm::BAR_BUTTON_HEIGHT), gm::BAR_BUTTON_HEIGHT, row.rtl);
    let last = content.path.len().saturating_sub(1);
    let mut parts = Vec::new();
    for place in &places {
        let rect = place.rect();
        let target = crumb_target(content.path, place);
        let (shown, label) = match place {
            CrumbPlace::Separator { .. } => {
                paint_separator(ctx, &tokens, rect, row.rtl);
                continue;
            }
            CrumbPlace::Segment { index, .. } => (*index, content.path[*index].label),
            CrumbPlace::Collapsed { covers, .. } => (target.unwrap_or(covers.start), BREADCRUMB_ELLIPSIS),
        };
        let current = matches!(place, CrumbPlace::Segment { index, .. } if *index == last);
        let click_index = target.unwrap_or(shown);
        if !content.path[click_index].actionable {
            paint_crumb(ctx, theme, rect, label, current, None, row.rtl);
            continue;
        }
        parts.push((GalleryPart::Crumb(content.path[shown].id), rect));
        let name = content.path[click_index].label;
        let bound = controls.bind_button(ctx, GalleryPart::Crumb(content.path[click_index].id), rect, true, children, || {
            button_node(format!("gallery-crumb-{click_index}"), name, rect)
        });
        let visual_state = if target.is_some() { Some(bound) } else { None };
        paint_crumb(ctx, theme, rect, label, current, visual_state, row.rtl);
    }
    parts
}

#[allow(clippy::too_many_arguments)]
fn paint_phone_bar<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    content: &GalleryScreenContent<'_>,
    center_y: f32,
    children: &mut Vec<NodeId>,
) -> Vec<(GalleryPart, Rect)> {
    let bar = spec.top_bar;
    let target = gm::PHONE_TOUCH_TARGET.min(bar.height - content.safe_area.top);
    let left = content.safe_area.left + gm::PHONE_TOP_PAD_X;
    let right = bar.max_x() - content.safe_area.right - gm::PHONE_TOP_PAD_X;
    let mut row = BarRow {
        center_y,
        lead: if content.rtl { right } else { left },
        trail: if content.rtl { left } else { right },
        rtl: content.rtl,
    };
    let mut parts = Vec::new();

    let tile = gm::HEADER_SIZE.tile();
    let lead = row.take_lead(target, target, gm::PHONE_BAR_GAP);
    let capy_child_slot = children.len();
    if content.nested {
        let back = if content.rtl { crate::CAPY_ICONS.submenu_arrow } else { crate::CAPY_ICONS.submenu_back };
        let state = controls.bind_button(ctx, GalleryPart::Back, lead, true, children, || {
            button_node("gallery-back", content.back_label, lead)
        });
        Button::new(CapyButton::Ghost, lead).icon(back).circle().state(state).paint(ctx, theme);
        parts.push((GalleryPart::Back, lead));
    }

    let crumbs = theme.breadcrumb_tokens();
    let title = content.path.last().map_or("", |crumb| crumb.label);
    let text_w = ctx.measure_text(title, crumbs.current, None).width.ceil();
    let browsing = !content.select_mode && !content.is_trash;
    if browsing || !spec.phone_portrait {
        if !browsing && !content.nested {
            row.inset_trail((target - tile) * 0.5);
        }
        let gap = if browsing { gm::PHONE_BAR_GAP } else { gm::BAR_GAP };
        let mut place = |save_all| row.take_actions(ctx, theme, compact_actions(content, save_all), [target; 2], gap);
        let shown = place(true);
        let (rest, actions) = if gm::PHONE_TITLE_PAD_X * 2.0 + text_w <= shown.0.free() { shown } else { place(false) };
        row = rest;
        parts.extend(paint_actions(ctx, controls, theme, &actions, children));
    }

    let (start, available) = (row.lead, row.free());
    let icon_visual = Rect::new(lead.x + (lead.width - tile) * 0.5, row.at(tile), tile, tile);
    if let Some(heading) = content.selection_count_label {
        if !content.nested {
            let before = children.len();
            paint_capy(ctx, controls, theme, lead, icon_visual, content, children);
            place_leading_capy(children, &mut parts, capy_child_slot, before, lead);
        }
        paint_heading(ctx, tokens, &row, start + if row.rtl { -gm::PHONE_TITLE_PAD_X } else { gm::PHONE_TITLE_PAD_X }, available - gm::PHONE_TITLE_PAD_X, heading);
        return parts;
    }
    let width = (gm::PHONE_TITLE_PAD_X * 2.0 + text_w).min(available);
    let title_rect = (width > 0.0).then(|| {
        let x = if row.rtl { start - width } else { start };
        Rect::new(x, row.at(target), width, target)
    });
    if !content.nested {
        let before = children.len();
        let hit_rect = if let Some(title_rect) = title_rect {
            let hit_rect = lead.union(title_rect);
            paint_phone_capy_title(
                ctx,
                controls,
                theme,
                &crumbs,
                hit_rect,
                icon_visual,
                title_rect,
                title,
                row.rtl,
                content,
                children,
            );
            hit_rect
        } else {
            paint_capy(ctx, controls, theme, lead, icon_visual, content, children);
            lead
        };
        place_leading_capy(children, &mut parts, capy_child_slot, before, hit_rect);
        return parts;
    }
    if let Some(rect) = title_rect {
        paint_folder_title(ctx, &crumbs, rect, title, row.rtl);
        parts.push((GalleryPart::Folder, rect));
    }
    parts
}

fn paint_folder_title<T, O>(ctx: &mut PaintCtx<'_, T, O>, tokens: &BreadcrumbTokens, rect: Rect, title: &str, rtl: bool) {
    let style = tokens.current;
    let text = Rect::new(rect.x + gm::PHONE_TITLE_PAD_X, rect.y + (rect.height - style.line_height) * 0.5, (rect.width - gm::PHONE_TITLE_PAD_X * 2.0).max(0.0), style.line_height);
    ctx.declare(text)
        .text(title, style, tokens.current_color, if rtl { TextAlign::End } else { TextAlign::Start })
        .max_lines(Some(1))
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_bottom_bar<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    bar: Rect,
    safe_area: EdgeInsets,
    rtl: bool,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) -> Vec<(GalleryPart, Rect)> {
    ctx.declare(bar).fill(tokens.bar_fill).finish();
    ctx.declare(Rect::new(bar.x, bar.y, bar.width, 1.0))
        .fill(tokens.bar_border)
        .finish();
    let actions = compact_actions(content, true);
    if actions.is_empty() {
        return Vec::new();
    }
    let inner_height = (bar.height - safe_area.bottom).max(0.0);
    let btn_h = gm::PHONE_TOUCH_TARGET.min(inner_height);
    let btn_y = bar.y + (inner_height - btn_h) * 0.5;
    let left = bar.x + safe_area.left + gm::PHONE_BAR_PAD_X;
    let right = bar.max_x() - safe_area.right - gm::PHONE_BAR_PAD_X;
    let mut parts = Vec::with_capacity(actions.len());
    if content.select_mode && !content.is_trash {
        let mut row = BarRow {
            center_y: btn_y + btn_h * 0.5,
            lead: if rtl { right } else { left },
            trail: if rtl { left } else { right },
            rtl,
        };
        if let Some((primary, icons)) = actions.split_last() {
            let primary_w = measure_chip_width(ctx, theme, primary, gm::PHONE_TOUCH_TARGET);
            let primary_rect = row.take_trail(primary_w, btn_h, gm::BAR_GAP);
            paint_chip(ctx, controls, theme, primary_rect, primary, children);
            parts.push((primary.part, primary_rect));
            for chip in icons {
                let w = measure_chip_width(ctx, theme, chip, gm::PHONE_TOUCH_TARGET);
                let rect = row.take_lead(w, btn_h, gm::BAR_GAP);
                paint_chip(ctx, controls, theme, rect, chip, children);
                parts.push((chip.part, rect));
            }
        }
        return parts;
    }
    let available = (right - left).max(1.0);
    let measured: Vec<f32> = actions
        .iter()
        .map(|chip| measure_chip_width(ctx, theme, chip, gm::PHONE_TOUCH_TARGET))
        .collect();
    let primary_index = actions
        .iter()
        .rposition(|chip| chip.class == CapyButton::Suggested);
    let widths = allocate_phone_bar_widths(
        &measured,
        primary_index,
        available,
        gm::BAR_GAP,
        gm::PHONE_TOUCH_TARGET,
    );
    let mut cursor = left;
    let order: Vec<usize> = if rtl {
        (0..actions.len()).rev().collect()
    } else {
        (0..actions.len()).collect()
    };
    for idx in order {
        let w = widths[idx];
        let rect = Rect::new(cursor, btn_y, w, btn_h);
        paint_chip(ctx, controls, theme, rect, &actions[idx], children);
        parts.push((actions[idx].part, rect));
        cursor += w + gm::BAR_GAP;
    }
    parts
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_banner<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    rect: Rect,
    safe_area: EdgeInsets,
    rtl: bool,
    banner: &GalleryBannerSpec<'_>,
    children: &mut Vec<NodeId>,
) {
    let fill = if banner.warning { tokens.banner_warning_fill } else { tokens.banner_fill };
    ctx.declare(rect).fill(fill).finish();
    ctx.declare(Rect::new(rect.x, rect.max_y() - 1.0, rect.width, 1.0))
        .fill(tokens.bar_border)
        .finish();
    let left = rect.x + safe_area.left + gm::BANNER_PAD_X;
    let right = rect.max_x() - safe_area.right - gm::BANNER_PAD_X;
    let btn_h = gm::BAR_BUTTON_HEIGHT.min(rect.height - gm::BAR_GAP);
    let btn_y = rect.y + (rect.height - btn_h) * 0.5;
    let mut trail = if rtl { left } else { right };

    let mut place_trail = |w: f32| -> Rect {
        if rtl {
            let x = trail;
            trail = x + w + gm::BAR_GAP;
            Rect::new(x, btn_y, w, btn_h)
        } else {
            let x = trail - w;
            trail = x - gm::BAR_GAP;
            Rect::new(x, btn_y, w, btn_h)
        }
    };

    if banner.dismissible {
        let chip = ActionChip {
            part: GalleryPart::BannerDismiss,
            author_id: "gallery-banner-dismiss",
            label: "",
            a11y_label: banner.dismiss_label,
            icon: Some(crate::CAPY_ICONS.window_close),
            class: CapyButton::Ghost,
            enabled: true,
            menu: false,
        };
        let r = place_trail(btn_h);
        paint_chip(ctx, controls, theme, r, &chip, children);
    }
    if let Some(secondary) = banner.secondary_label {
        let chip = ActionChip {
            part: GalleryPart::BannerSecondary,
            author_id: "gallery-banner-secondary",
            label: secondary,
            a11y_label: secondary,
            icon: None,
            class: CapyButton::Standard,
            enabled: true,
            menu: false,
        };
        let w = measure_chip_width(ctx, theme, &chip, gm::BAR_BUTTON_MIN_WIDTH);
        let r = place_trail(w);
        paint_chip(ctx, controls, theme, r, &chip, children);
    }
    if let Some(primary) = banner.primary_label {
        let chip = ActionChip {
            part: GalleryPart::BannerPrimary,
            author_id: "gallery-banner-primary",
            label: primary,
            a11y_label: primary,
            icon: None,
            class: CapyButton::Suggested,
            enabled: true,
            menu: false,
        };
        let w = measure_chip_width(ctx, theme, &chip, gm::BAR_BUTTON_MIN_WIDTH);
        let r = place_trail(w);
        paint_chip(ctx, controls, theme, r, &chip, children);
    }

    let (text_x, text_w) = if rtl {
        (trail, (right - trail).max(0.0))
    } else {
        (left, (trail - left).max(0.0))
    };
    if text_w > 0.0 {
        let text_rect = Rect::new(
            text_x,
            rect.y + (rect.height - tokens.title_style.line_height) * 0.5,
            text_w,
            tokens.title_style.line_height,
        );
        let align = if rtl { TextAlign::End } else { TextAlign::Start };
        ctx.declare(text_rect)
            .text(banner.message, tokens.title_style, tokens.banner_text, align)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }
}

pub(crate) fn paint_trash_note<T, O>(
    ctx: &mut PaintCtx<'_, T, O>,
    tokens: &GalleryTokens,
    rect: Rect,
    safe_area: EdgeInsets,
    rtl: bool,
    note: &str,
) {
    let left = rect.x + safe_area.left + gm::BANNER_PAD_X;
    let width = (rect.width - safe_area.left - safe_area.right - gm::BANNER_PAD_X * 2.0).max(0.0);
    let text_rect = Rect::new(
        left,
        rect.y + (rect.height - tokens.detail_style.line_height) * 0.5,
        width,
        tokens.detail_style.line_height,
    );
    let align = if rtl { TextAlign::End } else { TextAlign::Start };
    ctx.declare(text_rect)
        .text(note, tokens.detail_style, tokens.detail_color, align)
        .max_lines(Some(1))
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_import_progress<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    rect: Rect,
    safe_area: EdgeInsets,
    rtl: bool,
    above_bottom_bar: bool,
    progress: &GalleryImportProgressSpec<'_>,
    children: &mut Vec<NodeId>,
) {
    ctx.declare(rect).fill(tokens.banner_fill).finish();
    let border_y = if above_bottom_bar { rect.y } else { rect.max_y() - 1.0 };
    ctx.declare(Rect::new(rect.x, border_y, rect.width, 1.0))
        .fill(tokens.bar_border)
        .finish();

    let pad_x = gm::BANNER_PAD_X;
    let left = rect.x + safe_area.left + pad_x;
    let right = rect.max_x() - safe_area.right - pad_x;
    let btn_h = gm::BAR_BUTTON_HEIGHT.min((rect.height - gm::BAR_GAP).max(20.0));
    let btn_y = rect.y + (rect.height - btn_h) * 0.5;
    let cancel_chip = ActionChip {
        part: GalleryPart::ImportCancel,
        author_id: "gallery-import-cancel",
        label: progress.cancel_label,
        a11y_label: progress.cancel_label,
        icon: None,
        class: CapyButton::Standard,
        enabled: true,
        menu: false,
    };
    let cancel_w = measure_chip_width(ctx, theme, &cancel_chip, gm::BAR_BUTTON_MIN_WIDTH);
    let (cancel_rect, content_left, content_right) = if rtl {
        let cancel_rect = Rect::new(left, btn_y, cancel_w, btn_h);
        (cancel_rect, cancel_rect.max_x() + gm::BANNER_GAP, right)
    } else {
        let cancel_rect = Rect::new(right - cancel_w, btn_y, cancel_w, btn_h);
        (cancel_rect, left, cancel_rect.x - gm::BANNER_GAP)
    };
    let mut status_children = Vec::new();
    paint_chip(ctx, controls, theme, cancel_rect, &cancel_chip, &mut status_children);

    let avail_w = (content_right - content_left).max(0.0);
    let label_natural = ctx.measure_text(progress.label, tokens.title_style, None).width.ceil();
    let bar_room = avail_w - label_natural - gm::BANNER_GAP;
    let label_w = if bar_room >= gm::IMPORT_PROGRESS_BAR_MIN_WIDTH {
        label_natural
    } else {
        avail_w
    };
    let text_y = rect.y + (rect.height - tokens.title_style.line_height) * 0.5;
    let (label_x, track_rect) = if rtl {
        let lx = (content_right - label_w).max(content_left);
        let track = (bar_room >= gm::IMPORT_PROGRESS_BAR_MIN_WIDTH).then(|| {
            Rect::new(
                content_left,
                rect.y + (rect.height - gm::IMPORT_PROGRESS_BAR_HEIGHT) * 0.5,
                (lx - gm::BANNER_GAP - content_left).max(0.0),
                gm::IMPORT_PROGRESS_BAR_HEIGHT,
            )
        });
        (lx, track)
    } else {
        let track = (bar_room >= gm::IMPORT_PROGRESS_BAR_MIN_WIDTH).then(|| {
            let tx = content_left + label_w + gm::BANNER_GAP;
            Rect::new(
                tx,
                rect.y + (rect.height - gm::IMPORT_PROGRESS_BAR_HEIGHT) * 0.5,
                (content_right - tx).max(0.0),
                gm::IMPORT_PROGRESS_BAR_HEIGHT,
            )
        });
        (content_left, track)
    };
    if label_w > 0.0 {
        let align = if rtl { TextAlign::End } else { TextAlign::Start };
        ctx.declare(Rect::new(label_x, text_y, label_w, tokens.title_style.line_height))
            .text(progress.label, tokens.title_style, tokens.title_color, align)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }
    if let Some(track) = track_rect
        && track.width > 2.0
    {
        let r = ctk_scene::Radii::capsule(track);
        ctx.declare(track).radii(r).fill(tokens.bar_border).finish();
        let fill_w = (track.width * progress.fraction.clamp(0.05, 1.0)).max(track.height);
        let fill_x = if rtl { track.max_x() - fill_w } else { track.x };
        ctx.declare(Rect::new(fill_x, track.y, fill_w.min(track.width), track.height))
            .radii(r)
            .fill(theme.palette.accent)
            .finish();
    }
    if ctx.declares_a11y() {
        let status_id = ctk::a11y::keyed_node(super::GALLERY_NODE_BASE, ctk::hash_key("gallery-import-progress"));
        let label = progress.label.to_owned();
        ctx.a11y_owned(None, status_id, controls.owner, move || {
            ctk::a11y::container_node(
                accesskit::Role::Status,
                "gallery-import-progress",
                label,
                ctk::a11y::ak_rect(rect),
                status_children,
            )
        });
        children.push(status_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{Component, Components, PaintCtx, SceneAssembly};
    use ctk_scene::TransformTree;

    struct Probe<F>(Option<F>);
    impl<F: FnOnce(&mut PaintCtx<'_, (), u8>)> Component for Probe<F> {
        type Key = u8;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = ();
        type Target = ();
        type Msg = ();
        fn key(&self) -> u8 { 0 }
        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, out: &mut PaintCtx<'_, (), u8>) {
            if let Some(f) = self.0.take() {
                f(out);
            }
        }
    }

    fn with_ctx<R>(size: [f32; 2], f: impl FnOnce(&mut PaintCtx<'_, (), u8>) -> R) -> R {
        CapyTheme::install_ui_font();
        ctk::with_shared_measurer(|m| {
            m.fonts().wait_until_ready();
            m.sync_fonts();
        });
        let mut out = None;
        let mut comps = Components::new(ctk_scene::CornerCurve::SQUIRCLE);
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0, ctk_scene::CornerCurve::SQUIRCLE);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        out.unwrap()
    }

    #[test]
    fn phone_bar_allocates_primary_width_first_at_412_and_narrow_widths() {
        let theme = CapyTheme::dark_default();
        with_ctx([412.0, 891.0], |ctx| {
            let labels = ["Duplicate", "Delete", "Done"];
            let chips = [
                ActionChip { part: GalleryPart::BulkDuplicate, author_id: "d", label: labels[0], a11y_label: labels[0], icon: None, class: CapyButton::Standard, enabled: true, menu: false },
                ActionChip { part: GalleryPart::BulkDelete, author_id: "x", label: labels[1], a11y_label: labels[1], icon: None, class: CapyButton::Destructive, enabled: true, menu: false },
                ActionChip { part: GalleryPart::SelectToggle, author_id: "s", label: labels[2], a11y_label: labels[2], icon: None, class: CapyButton::Suggested, enabled: true, menu: false },
            ];
            let measured: Vec<f32> = chips
                .iter()
                .map(|c| measure_chip_width(ctx, &theme, c, gm::PHONE_TOUCH_TARGET))
                .collect();
            let available_412 = 412.0 - gm::PHONE_BAR_PAD_X * 2.0;
            let widths = allocate_phone_bar_widths(&measured, Some(2), available_412, gm::BAR_GAP, gm::PHONE_TOUCH_TARGET);
            assert!(widths[2] >= measured[2], "primary button must not truncate at 412px: {:?} vs {:?}", widths, measured);
            assert!(widths[0] >= measured[0] && widths[1] >= measured[1]);
            let sum: f32 = widths.iter().sum::<f32>() + gm::BAR_GAP * 2.0;
            assert!((sum - available_412).abs() < 0.01);

            let tight = [110.0, 120.0, 170.0];
            let tight_widths = allocate_phone_bar_widths(&tight, Some(2), 300.0, gm::BAR_GAP, gm::PHONE_TOUCH_TARGET);
            assert_eq!(tight_widths[2], 170.0, "primary action keeps full width first on tight bar");
        });
    }

    #[test]
    fn import_progress_bar_sits_below_top_bar_on_desktop_and_above_bottom_bar_on_phone_portrait() {
        let desktop = GalleryLayoutSpec::compute_with_progress(
            [1280.0, 800.0],
            ctk::EdgeInsets::default(),
            0.0,
            false,
            false,
            false,
            false,
            false,
            true,
            4,
            1.0,
            layer_ui::gallery::SIDEBAR_WIDTH,
        );
        let d_prog = desktop.import_progress.expect("desktop import progress rect");
        let sidebar = desktop.sidebar.expect("desktop sidebar");
        assert!((d_prog.x - sidebar.max_x()).abs() < 0.01);
        assert!((d_prog.y - desktop.top_bar.max_y()).abs() < 0.01);
        assert!((desktop.scroll_viewport.y - d_prog.max_y()).abs() < 0.01);
        assert!(desktop.bottom_bar.is_none());

        let phone = GalleryLayoutSpec::compute_with_progress(
            [390.0, 844.0],
            ctk::EdgeInsets::default(),
            0.0,
            true,
            false,
            true,
            false,
            false,
            true,
            4,
            0.0,
            layer_ui::gallery::SIDEBAR_WIDTH,
        );
        let p_bar = phone.bottom_bar.expect("phone portrait bottom bar");
        let p_prog = phone.import_progress.expect("phone portrait import progress rect");
        assert!((p_prog.max_y() - p_bar.y).abs() < 0.01);
        assert!((phone.scroll_viewport.max_y() - p_prog.y).abs() < 0.01);
        assert!((phone.scroll_viewport.y - phone.top_bar.max_y()).abs() < 0.01);
    }
}
