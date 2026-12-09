use accesskit::NodeId;
use ctk::{Button, ButtonCatalog, EdgeInsets, Interaction, LocalHit, PaintCtx, WindowControls};
use ctk_scene::{Rect, TextAlign, TextTruncate};
use layer_ui::HeaderSize;

use crate::components::header::window_control_metrics;
use crate::metrics::gallery as gm;
use crate::{CapyButton, CapyTheme, CapyWindowControl, GalleryTokens};

use super::{
    GalleryBannerSpec, GalleryLayoutSpec, GalleryMount, GalleryPart, GalleryScreenContent,
    button_node, gallery_window_control_insets,
};

struct ActionChip<'a> {
    part: GalleryPart,
    author_id: &'static str,
    label: &'a str,
    icon: Option<&'static str>,
    class: CapyButton,
    enabled: bool,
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
    measure_button_width(ctx, theme, chip.class, chip.label, chip.icon.is_some(), min_width)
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
        || button_node(chip.author_id, chip.label, rect),
    );
    let mut button = Button::new(chip.class, rect).state(state);
    if !chip.label.is_empty() {
        button = button.label(chip.label);
    }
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
                icon: None,
                class: CapyButton::Destructive,
                enabled: content.empty_trash_enabled,
            });
        }
        return actions;
    }
    if content.select_mode {
        if let Some(share_label) = content.share_label {
            actions.push(ActionChip {
                part: GalleryPart::BulkShare,
                author_id: "gallery-bulk-share",
                label: share_label,
                icon: Some("layer-share-symbolic"),
                class: CapyButton::Standard,
                enabled: content.has_selection,
            });
        }
        actions.push(ActionChip {
            part: GalleryPart::BulkDuplicate,
            author_id: "gallery-bulk-duplicate",
            label: content.duplicate_label,
            icon: None,
            class: CapyButton::Standard,
            enabled: content.has_selection,
        });
        if content.can_stack_selection {
            actions.push(ActionChip {
                part: GalleryPart::BulkStack,
                author_id: "gallery-bulk-stack",
                label: content.stack_label,
                icon: None,
                class: CapyButton::Standard,
                enabled: content.has_selection,
            });
        }
        if let Some(move_label) = content.move_to_primary_label
            && content.can_move_selection
        {
            actions.push(ActionChip {
                part: GalleryPart::BulkMoveToPrimary,
                author_id: "gallery-bulk-move-primary",
                label: move_label,
                icon: None,
                class: CapyButton::Standard,
                enabled: content.has_selection,
            });
        }
        actions.push(ActionChip {
            part: GalleryPart::BulkDelete,
            author_id: "gallery-bulk-delete",
            label: content.delete_label,
            icon: None,
            class: CapyButton::Destructive,
            enabled: content.has_selection,
        });
        actions.push(ActionChip {
            part: GalleryPart::SelectAll,
            author_id: "gallery-select-all",
            label: content.select_all_label,
            icon: None,
            class: CapyButton::Standard,
            enabled: !content.items.is_empty(),
        });
        actions.push(ActionChip {
            part: GalleryPart::SelectToggle,
            author_id: "gallery-select-done",
            label: content.done_label,
            icon: None,
            class: CapyButton::Suggested,
            enabled: true,
        });
        return actions;
    }

    if content.can_select {
        actions.push(ActionChip {
            part: GalleryPart::SelectToggle,
            author_id: "gallery-select",
            label: content.select_label,
            icon: None,
            class: CapyButton::Standard,
            enabled: true,
        });
    }
    if content.can_import {
        actions.push(ActionChip {
            part: GalleryPart::Import,
            author_id: "gallery-import",
            label: content.import_label,
            icon: None,
            class: CapyButton::Standard,
            enabled: true,
        });
    }
    if content.can_create {
        actions.push(ActionChip {
            part: GalleryPart::NewDrawing,
            author_id: "gallery-new",
            label: content.new_label,
            icon: Some("list-add-symbolic"),
            class: CapyButton::Suggested,
            enabled: true,
        });
    }
    actions
}

pub(crate) fn paint_top_bar<O: Copy + Eq + std::hash::Hash>(
    ctx: &mut PaintCtx<'_, LocalHit, O>,
    controls: &mut GalleryMount<O>,
    theme: &CapyTheme,
    tokens: &GalleryTokens,
    spec: &GalleryLayoutSpec,
    content: &GalleryScreenContent<'_>,
    children: &mut Vec<NodeId>,
) -> Option<Rect> {
    let bar = spec.top_bar;
    ctx.declare(bar).fill(tokens.bar_fill).finish();
    ctx.declare(Rect::new(bar.x, bar.max_y() - 1.0, bar.width, 1.0))
        .fill(tokens.bar_border)
        .finish();

    if !spec.phone && ctx.interactive {
        ctx.window_drag_hit(bar, controls.hit(GalleryPart::DragRegion));
    }

    let wc_insets = if spec.phone {
        [0.0, 0.0]
    } else {
        gallery_window_control_insets(content.chrome, content.window_control_order)
    };
    let pad_x = if spec.phone { gm::PHONE_BAR_PAD_X } else { gm::BAR_PAD_X };
    let left_edge = content.safe_area.left.max(wc_insets[0]) + pad_x;
    let right_edge = bar.max_x() - content.safe_area.right.max(wc_insets[1]) - pad_x;
    let inner_top = content.safe_area.top;
    let inner_height = (bar.height - inner_top).max(0.0);
    let btn_h = if spec.phone { gm::PHONE_TOUCH_TARGET.min(inner_height) } else { gm::BAR_BUTTON_HEIGHT };
    let btn_y = inner_top + (inner_height - btn_h) * 0.5;

    let mut lead_cursor = if content.rtl { right_edge } else { left_edge };
    let mut trail_cursor = if content.rtl { left_edge } else { right_edge };

    let mut back_rect = None;
    if let Some(back_label) = content.back_label {
        let chip = ActionChip {
            part: GalleryPart::Back,
            author_id: "gallery-back",
            label: back_label,
            icon: Some(if content.rtl { crate::CAPY_ICONS.submenu_arrow } else { crate::CAPY_ICONS.submenu_back }),
            class: CapyButton::Ghost,
            enabled: true,
        };
        let min_w = if spec.phone { gm::PHONE_TOUCH_TARGET } else { gm::BAR_BUTTON_MIN_WIDTH };
        let w = measure_chip_width(ctx, theme, &chip, min_w);
        let rect = if content.rtl {
            let x = lead_cursor - w;
            lead_cursor = x - gm::BAR_GAP;
            Rect::new(x, btn_y, w, btn_h)
        } else {
            let x = lead_cursor;
            lead_cursor = x + w + gm::BAR_GAP;
            Rect::new(x, btn_y, w, btn_h)
        };
        paint_chip(ctx, controls, theme, rect, &chip, children);
        back_rect = Some(rect);
    }

    if !spec.phone_portrait {
        let actions = bar_actions(content);
        let min_w = if spec.phone { gm::PHONE_TOUCH_TARGET } else { gm::BAR_BUTTON_MIN_WIDTH };
        for chip in actions.iter().rev() {
            let w = measure_chip_width(ctx, theme, chip, min_w);
            let rect = if content.rtl {
                let x = trail_cursor;
                trail_cursor = x + w + gm::BAR_GAP;
                Rect::new(x, btn_y, w, btn_h)
            } else {
                let x = trail_cursor - w;
                trail_cursor = x - gm::BAR_GAP;
                Rect::new(x, btn_y, w, btn_h)
            };
            paint_chip(ctx, controls, theme, rect, chip, children);
        }
    }

    let (title_x, title_w) = if content.rtl {
        (trail_cursor, (lead_cursor - trail_cursor).max(0.0))
    } else {
        (lead_cursor, (trail_cursor - lead_cursor).max(0.0))
    };
    let heading = content.selection_count_label.unwrap_or(content.title);
    if title_w > 0.0 {
        let title_rect = Rect::new(
            title_x,
            inner_top + (inner_height - tokens.heading_style.line_height) * 0.5,
            title_w,
            tokens.heading_style.line_height,
        );
        let align = if content.rtl { TextAlign::End } else { TextAlign::Start };
        ctx.declare(title_rect)
            .text(heading, tokens.heading_style, tokens.title_color, align)
            .max_lines(Some(1))
            .text_truncate(TextTruncate::Ellipsis)
            .finish();
    }

    if !spec.phone {
        let wc = WindowControls {
            class_standard: CapyWindowControl::Standard,
            class_close: CapyWindowControl::Close,
            metrics: window_control_metrics(HeaderSize::Medium),
            viewport_width: bar.width,
            chrome: content.chrome,
        };
        let labels = content.window_control_labels;
        wc.paint_ordered(ctx, theme, content.window_control_order, |ctx, button, rect| {
            let label = labels.label_for(button, content.chrome.maximized).to_owned();
            controls.bind_button(ctx, GalleryPart::WindowControl(button), rect, true, children, || {
                ctk::a11y::action_button(label, rect)
            })
        });
    }

    back_rect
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
) {
    ctx.declare(bar).fill(tokens.bar_fill).finish();
    ctx.declare(Rect::new(bar.x, bar.y, bar.width, 1.0))
        .fill(tokens.bar_border)
        .finish();
    let actions = bar_actions(content);
    if actions.is_empty() {
        return;
    }
    let inner_height = (bar.height - safe_area.bottom).max(0.0);
    let btn_h = gm::PHONE_TOUCH_TARGET.min(inner_height);
    let btn_y = bar.y + (inner_height - btn_h) * 0.5;
    let left = bar.x + safe_area.left + gm::PHONE_BAR_PAD_X;
    let right = bar.max_x() - safe_area.right - gm::PHONE_BAR_PAD_X;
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
        cursor += w + gm::BAR_GAP;
    }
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
            icon: Some(crate::CAPY_ICONS.window_close),
            class: CapyButton::Ghost,
            enabled: true,
        };
        let r = place_trail(btn_h);
        let state = controls.bind_button(ctx, chip.part, r, true, children, || {
            button_node(chip.author_id, banner.dismiss_label, r)
        });
        Button::new(chip.class, r).icon(crate::CAPY_ICONS.window_close).state(state).paint(ctx, theme);
    }
    if let Some(secondary) = banner.secondary_label {
        let chip = ActionChip {
            part: GalleryPart::BannerSecondary,
            author_id: "gallery-banner-secondary",
            label: secondary,
            icon: None,
            class: CapyButton::Standard,
            enabled: true,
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
            icon: None,
            class: CapyButton::Suggested,
            enabled: true,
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

#[cfg(test)]
mod tests {
    use super::*;
    use ctk::{ButtonCatalog, Component, Components, Interaction, PaintCtx, SceneAssembly};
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
        let mut comps = Components::new();
        comps.push(Probe(Some(|ctx: &mut PaintCtx<'_, (), u8>| {
            out = Some(f(ctx));
        })));
        let mut assembly = SceneAssembly::new(TransformTree::new(), size, 1.0, 0.0);
        let mut target = assembly.splice_target();
        comps.build_scene(&(), size, 1.0, &mut target);
        out.unwrap()
    }

    #[test]
    fn desktop_new_drawing_chip_fits_full_button_label_and_icon() {
        for theme in [CapyTheme::light_default(), CapyTheme::dark_default()] {
            with_ctx([1440.0, 900.0], |ctx| {
                let chip = ActionChip {
                    part: GalleryPart::NewDrawing,
                    author_id: "gallery-new",
                    label: "New drawing…",
                    icon: Some("list-add-symbolic"),
                    class: CapyButton::Suggested,
                    enabled: true,
                };
                let width = measure_chip_width(ctx, &theme, &chip, gm::BAR_BUTTON_MIN_WIDTH);
                let style = theme.button_style(chip.class, ctx.tone, Interaction::NONE);
                let text_w = ctx.measure_text(chip.label, style.text, None).width;
                let inner_text_space = width - style.pad_x * 2.0 - style.icon_size - style.gap;
                assert!(
                    inner_text_space >= text_w,
                    "chip width {width} leaves {inner_text_space}px for label needing {text_w}px"
                );
            });
        }
    }

    #[test]
    fn phone_bar_allocates_primary_width_first_at_412_and_narrow_widths() {
        let theme = CapyTheme::dark_default();
        with_ctx([412.0, 891.0], |ctx| {
            let labels = ["Select", "Import…", "New drawing…"];
            let chips = [
                ActionChip { part: GalleryPart::SelectToggle, author_id: "s", label: labels[0], icon: None, class: CapyButton::Standard, enabled: true },
                ActionChip { part: GalleryPart::Import, author_id: "i", label: labels[1], icon: None, class: CapyButton::Standard, enabled: true },
                ActionChip { part: GalleryPart::NewDrawing, author_id: "n", label: labels[2], icon: Some("list-add-symbolic"), class: CapyButton::Suggested, enabled: true },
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
}
