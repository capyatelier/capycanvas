use accesskit::NodeId;
use ctk::{Button, CursorRole, GestureAxis, Interaction, LocalHit, PaintCtx, ScrollAreaKey, ScrollSpec, hash_key};
use ctk::widget::ScrollbarTrack;
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign, TextTruncate};

use crate::metrics::gallery as gm;
use crate::components::controls::paint_separator;
use crate::{CAPY_ICONS, CapyButton, CapyClass, CapySeparator, CapyTheme, GalleryTokens};

use super::{GalleryMount, GalleryPart, GalleryScreenContent, button_node, sidebar_width_bounds};

const SIDEBAR_PAD_X: f32 = 10.0;
const SIDEBAR_PAD_Y: f32 = 10.0;
const LOCATION_ROW_H: f32 = 46.0;
const NESTED_ROW_H: f32 = 34.0;
const ACTION_ROW_H: f32 = 36.0;
const ROW_RADIUS: f32 = ACTION_ROW_H * 0.5;
const ROW_GAP: f32 = 4.0;
const DISCLOSURE_SLOT: f32 = 24.0;
const NESTED_INDENT: f32 = 20.0;
const MAX_INDENT_STEPS: usize = 4;
const ROW_PAD_END: f32 = 10.0;
const ICON_SIZE: f32 = 16.0;
const ICON_GAP: f32 = 10.0;
const COUNT_W: f32 = 34.0;

pub fn gallery_sidebar_scroll_key() -> ScrollAreaKey {
    ScrollAreaKey(hash_key("gallery-sidebar-scroll"))
}

pub struct GallerySidebarItemSpec<'a> {
    pub id: u64,
    pub label: &'a str,
    pub subtitle: Option<&'a str>,
    pub count: Option<usize>,
    pub active: bool,
    pub unavailable: bool,
    pub depth: usize,
    pub expanded: Option<bool>,
    pub is_add: bool,
    pub is_trash: bool,
    pub reconnect_label: &'a str,
}

impl GallerySidebarItemSpec<'_> {
    fn pinned(&self) -> bool {
        self.is_add || self.is_trash
    }

    fn height(&self) -> f32 {
        if self.pinned() {
            ACTION_ROW_H
        } else if self.depth > 0 {
            NESTED_ROW_H
        } else {
            LOCATION_ROW_H
        }
    }

    fn part(&self) -> GalleryPart {
        if self.is_add {
            GalleryPart::SidebarAddFolder
        } else if self.is_trash {
            GalleryPart::SidebarTrash
        } else {
            GalleryPart::SidebarEntry(self.id)
        }
    }
}

fn tree_rows<'s, 'a>(items: &'s [GallerySidebarItemSpec<'a>]) -> Vec<(usize, &'s GallerySidebarItemSpec<'a>)> {
    let mut collapsed_at: Option<usize> = None;
    let mut rows = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        if item.pinned() || collapsed_at.is_some_and(|depth| item.depth > depth) {
            continue;
        }
        collapsed_at = (item.expanded == Some(false)).then_some(item.depth);
        rows.push((index, item));
    }
    rows
}

fn indent(depth: usize) -> f32 {
    depth.min(MAX_INDENT_STEPS) as f32 * NESTED_INDENT
}

fn span_x(row: Rect, rtl: bool, start: f32, width: f32) -> f32 {
    if rtl { row.max_x() - start - width } else { row.x + start }
}

fn disclosure_width(phone: bool) -> f32 {
    if phone { gm::PHONE_TOUCH_TARGET } else { DISCLOSURE_SLOT }
}

pub(super) fn touch_edge<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    viewport: Rect,
    margin: f32,
    trailing: bool,
    max_scroll_y: f32,
) {
    if ctx.interactive {
        let x = if trailing { viewport.max_x() - margin } else { viewport.x };
        ctx.hit_touch_only(Rect::new(x, viewport.y, margin, viewport.height + max_scroll_y), controls.hit(GalleryPart::SidebarDivider));
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn paint_sidebar<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    panel: Rect,
    settled: Rect,
    scrim: Option<Rect>,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) -> (Vec<(GalleryPart, Rect)>, Option<ScrollbarTrack>) {
    let mut parts = Vec::new();
    if let Some(scrim_rect) = scrim {
        let alpha = theme.palette.scrim.0[3] * content.sidebar_progress.clamp(0.0, 1.0);
        ctx.declare(scrim_rect).fill(theme.palette.scrim.with_alpha(alpha)).finish();
        if ctx.interactive {
            ctx.hit_unconditional_cursor(scrim_rect, CursorIcon::Default, controls.hit(GalleryPart::SidebarScrim));
        }
    }
    if panel.width <= 0.5 || panel.height <= 0.5 {
        return (parts, None);
    }

    let fill = if content.phone { tokens.bar_fill } else { tokens.sidebar_fill };
    ctx.declare(panel).fill(fill).finish();
    let line = theme.metrics.spacing.separator;
    let rule = if content.phone { line } else { 0.0 };
    let panel_hit = controls.hit(GalleryPart::SidebarPanel);
    if ctx.interactive {
        ctx.hit_unconditional_cursor(panel, CursorIcon::Default, panel_hit);
    }

    let scrollbar_track = ctx.with_clip(panel, Radii::ZERO, |ctx| {
        let trash: Vec<_> = content.sidebar_items.iter().enumerate().filter(|(_, item)| item.is_trash).collect();
        let add = content.sidebar_items.iter().enumerate().find(|(_, item)| item.is_add);
        let trash_h = if trash.is_empty() {
            0.0
        } else {
            rule + SIDEBAR_PAD_Y * 2.0 + trash.iter().map(|(_, item)| item.height() + ROW_GAP).sum::<f32>() - ROW_GAP
        };
        let list = Rect::new(settled.x, settled.y, settled.width, (settled.height - trash_h).max(0.0));
        let inner_x = settled.x + SIDEBAR_PAD_X;
        let inner_w = (settled.width - SIDEBAR_PAD_X * 2.0).max(0.0);
        let rows = tree_rows(content.sidebar_items);
        let rows_h = rows.iter().map(|(_, item)| item.height() + ROW_GAP).sum::<f32>();
        let guard = ctx.begin_scroll(
            content.scroll_transforms,
            ScrollSpec {
                key: gallery_sidebar_scroll_key(),
                viewport: list,
                content_height: SIDEBAR_PAD_Y * 2.0 + rows_h + add.map_or(-ROW_GAP, |(_, item)| item.height()),
                offset_y: content.sidebar_scroll_offset_y,
                axis: GestureAxis::Vertical,
            },
            |_, _| panel_hit,
        );
        let scroll_y = guard.scope.offset_y;
        let add_row = add.map(|(index, item)| {
            let natural = list.y + SIDEBAR_PAD_Y + rows_h - scroll_y;
            let pinned = list.max_y() - SIDEBAR_PAD_Y - item.height();
            (index, item, Rect::new(inner_x, natural.min(pinned), inner_w, item.height()), natural > pinned + 0.5)
        });
        let shown = match add_row {
            Some((_, _, row, true)) => Rect::new(list.x, list.y, list.width, (row.y - SIDEBAR_PAD_Y - list.y).max(0.0)),
            _ => list,
        };
        let mut y = list.y + SIDEBAR_PAD_Y;
        for (index, item) in rows {
            let row = Rect::new(inner_x, y, inner_w, item.height());
            let painted = paint_row(ctx, controls, theme, tokens, content, index, item, row, children);
            parts.extend(
                painted
                    .into_iter()
                    .map(|(part, rect)| (part, rect.translate(0.0, -scroll_y).intersect(shown)))
                    .filter(|(_, rect)| !rect.is_empty()),
            );
            y = row.max_y() + ROW_GAP;
        }
        if scrim.is_none() {
            touch_edge(ctx, controls, list, SIDEBAR_PAD_X, !content.rtl, guard.scope.max_scroll_y);
        }
        let scrollbar_hit = controls.hit(GalleryPart::SidebarScrollbar);
        let scrollbar_state = ctx.interaction_for_owned(&controls.owner, &scrollbar_hit, None);
        let scrollbar_track = match content.sidebar_scrollbar_presentation.filter(|_| guard.scope.max_scroll_y > 0.5) {
            Some(presentation) => {
                let edge = settled.max_x() - if content.rtl || scrim.is_some() { line } else { gm::SIDEBAR_DIVIDER_REACH };
                let track_h = add.map_or(list.height, |(_, item)| (list.height - item.height() - SIDEBAR_PAD_Y * 2.0).max(0.0));
                let viewport = Rect::new(list.x, list.y, (edge - list.x).max(0.0), track_h);
                let track = ctx.end_scroll_with_bar(guard, viewport, edge, CapyClass, scrollbar_state, presentation, theme);
                if let Some(track) = track {
                    ctx.scrollbar_hit(track, scrollbar_hit);
                }
                track
            }
            None => {
                ctx.end_scroll(guard);
                None
            }
        };

        if let Some((index, item, row, stuck)) = add_row {
            if stuck {
                ctx.declare(Rect::new(list.x, shown.max_y(), list.width, list.max_y() - shown.max_y()))
                    .fill(fill)
                    .finish();
                paint_separator(ctx, theme, Rect::new(inner_x, shown.max_y(), inner_w, line), CapySeparator::Border);
            }
            parts.extend(paint_row(ctx, controls, theme, tokens, content, index, item, row, children));
        }

        if !trash.is_empty() {
            if content.phone {
                paint_separator(ctx, theme, Rect::new(inner_x, list.max_y(), inner_w, rule), CapySeparator::Border);
            }
            let mut y = list.max_y() + rule + SIDEBAR_PAD_Y;
            for (index, item) in trash {
                let row = Rect::new(inner_x, y, inner_w, item.height());
                parts.extend(paint_row(ctx, controls, theme, tokens, content, index, item, row, children));
                y = row.max_y() + ROW_GAP;
            }
        }
        scrollbar_track
    });
    if content.phone {
        let border_x = if content.rtl { panel.x } else { panel.max_x() - line };
        paint_separator(ctx, theme, Rect::new(border_x, panel.y, line, panel.height), CapySeparator::Border);
    }

    if scrim.is_none() && ctx.interactive {
        let edge = if content.rtl { panel.x } else { panel.max_x() };
        let grip = Rect::new(edge - gm::SIDEBAR_DIVIDER_REACH, panel.y, gm::SIDEBAR_DIVIDER_REACH * 2.0, panel.height);
        let hit = controls.hit(GalleryPart::SidebarDivider);
        ctx.hit_unconditional_cursor(grip, CursorRole::Divider { columns: true }.icon(), hit);
        let node = GalleryPart::SidebarDivider.node();
        ctk::paint::MountedFocus::Numeric.register(ctx, controls.owner, hit, node);
        let state = ctx.interaction_for_owned(&controls.owner, &hit, Some(node));
        ctx.declare(grip).focus_ring(tokens.focus_ring(state)).finish();
        if ctx.declares_a11y() && !children.contains(&node) {
            children.push(node);
            let [min, max] = sidebar_width_bounds(content.viewport[0]);
            ctx.a11y_owned(None, node, controls.owner, || {
                let mut splitter = ctk::a11y::splitter_node("gallery-sidebar-edge", grip, true);
                splitter.set_numeric_value(f64::from(content.sidebar_width));
                splitter.set_min_numeric_value(f64::from(min));
                splitter.set_max_numeric_value(f64::from(max));
                splitter.set_numeric_value_step(f64::from(gm::SIDEBAR_WIDTH_STEP));
                splitter
            });
        }
    }
    (parts, scrollbar_track)
}

#[allow(clippy::too_many_arguments)]
fn paint_row<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    content: &GalleryScreenContent<'_>,
    index: usize,
    item: &GallerySidebarItemSpec<'_>,
    row: Rect,
    children: &mut Vec<NodeId>,
) -> Vec<(GalleryPart, Rect)> {
    let (m, rtl) = (&theme.metrics, content.rtl);
    let part = item.part();
    let mut parts = vec![(part, row)];
    let author_id = match part {
        GalleryPart::SidebarAddFolder => "gallery-sidebar-add-folder".to_owned(),
        GalleryPart::SidebarTrash => format!("gallery-sidebar-trash-{index}"),
        _ => format!("gallery-sidebar-entry-{index}"),
    };
    let state = controls.bind_button(ctx, part, row, true, children, || {
        let mut node = button_node(author_id, item.label, row);
        if let Some(subtitle) = item.subtitle {
            node.set_description(subtitle);
        }
        if let Some(expanded) = item.expanded {
            node.set_expanded(expanded);
            node.add_action(if expanded { accesskit::Action::Collapse } else { accesskit::Action::Expand });
        }
        node
    });
    let drop_target = content.sidebar_drop_target == Some(index);
    Button::new(CapyButton::ListRow, row)
        .radius(ROW_RADIUS)
        .state(state.with(Interaction::SELECTED, item.active || drop_target))
        .paint(ctx, theme);
    if drop_target {
        ctx.declare(row)
            .radius(ROW_RADIUS)
            .border(tokens.card_selected_border)
            .finish();
    }

    let icon_start = disclosure_width(content.phone) + indent(item.depth);
    let icon_y = row.y + (row.height - ICON_SIZE) * 0.5;
    let icon_rect = Rect::new(span_x(row, rtl, icon_start, ICON_SIZE), icon_y, ICON_SIZE, ICON_SIZE);
    let accent = tokens.card_selected_border.color;
    let (icon_name, icon_color, title_color) = if item.is_add {
        ("list-add-symbolic", accent, accent)
    } else if item.unavailable {
        ("folder-open-symbolic", tokens.detail_color.with_alpha(m.field.disabled_opacity), tokens.detail_color)
    } else {
        let name = if item.is_trash {
            "user-trash-symbolic"
        } else if item.depth > 0 {
            "folder-symbolic"
        } else {
            "folder-open-symbolic"
        };
        (name, if item.active { tokens.title_color } else { tokens.detail_color }, tokens.title_color)
    };
    ctx.declare(icon_rect).icon(icon_name, icon_color, Some(ICON_SIZE)).finish();

    let reconnect = item.unavailable.then(|| {
        let width = super::bar::measure_button_width(ctx, theme, CapyButton::Ghost, item.reconnect_label, false, 64.0)
            .min((row.width * 0.45).max(48.0));
        let height = 28.0_f32.min(row.height - 6.0).max(20.0);
        let x = span_x(row, rtl, row.width - width - m.spacing.sm, width);
        Rect::new(x, row.y + (row.height - height) * 0.5, width, height)
    });
    let trail = match reconnect {
        Some(rect) => rect.width + m.spacing.sm * 2.0,
        None if item.count.is_some() => ROW_PAD_END + COUNT_W + m.spacing.sm,
        None => ROW_PAD_END,
    };
    let text_start = icon_start + ICON_SIZE + ICON_GAP;
    let text_w = (row.width - text_start - trail).max(0.0);
    let text_x = span_x(row, rtl, text_start, text_w);
    let align = if rtl { TextAlign::End } else { TextAlign::Start };
    let title_h = tokens.title_style.line_height;
    let detail_h = tokens.detail_style.line_height;
    let block_h = item.subtitle.map_or(title_h, |_| title_h + detail_h);
    let top = row.y + (row.height - block_h) * 0.5;
    ctx.declare(Rect::new(text_x, top, text_w, title_h))
        .text(item.label, tokens.title_style, title_color, align)
        .max_lines(Some(1))
        .text_truncate(TextTruncate::Ellipsis)
        .finish();
    if let Some(subtitle) = item.subtitle {
        let subtitle_w = if reconnect.is_some() { text_w } else { (row.width - text_start - ROW_PAD_END).max(0.0) };
        ctx.declare(Rect::new(span_x(row, rtl, text_start, subtitle_w), top + title_h, subtitle_w, detail_h))
            .text(subtitle, tokens.detail_style, tokens.detail_color, align)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }

    if let Some(count) = item.count.filter(|_| reconnect.is_none()) {
        let count_rect = Rect::new(
            span_x(row, rtl, row.width - ROW_PAD_END - COUNT_W, COUNT_W),
            top + (title_h - detail_h) * 0.5,
            COUNT_W,
            detail_h,
        );
        let count_align = if rtl { TextAlign::Start } else { TextAlign::End };
        ctx.declare(count_rect)
            .text(count.to_string(), tokens.detail_style, tokens.detail_color, count_align)
            .max_lines(Some(1))
            .finish();
    }

    if let Some(rect) = reconnect {
        let part = GalleryPart::SidebarReconnect(item.id);
        let state = controls.bind_button(ctx, part, rect, true, children, || {
            button_node(format!("gallery-sidebar-reconnect-{index}"), item.reconnect_label, rect)
        });
        Button::new(CapyButton::Ghost, rect).label(item.reconnect_label).state(state).paint(ctx, theme);
        parts.push((part, rect));
    }

    if let Some(expanded) = item.expanded {
        let width = disclosure_width(content.phone);
        let slot = Rect::new(span_x(row, rtl, indent(item.depth), width), row.y, width, row.height);
        let turn = if expanded { 90.0 } else if rtl { 180.0 } else { 0.0 };
        ctx.declare(slot).icon(CAPY_ICONS.submenu_arrow, tokens.title_color, Some(m.icon.chevron)).atlas_rotation(turn).finish();
    }
    parts
}
