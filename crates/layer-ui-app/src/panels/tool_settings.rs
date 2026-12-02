use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{Panel, PanelScrollMeasurement, ToolOption, ToolSetting, UiAction};
use ctk_scene::{Radii, Rect, TextAlign};
use ctk::{ScrollView, SliderGroup, SliderId};

use crate::inventory::ElementKind;
use crate::panel_ctx::{
    NumericSliderProps, PaintTarget, PanelContentContext, paint_gradient_bar_def,
    paint_numeric_slider, scroll_keys,
};
use crate::panels::{AppMsg, AppSliderGroup, PanelDeps, PanelMeasureContext, PanelView};
use crate::theme::UiTheme;

pub struct ToolSettingsPanel {
    sliders: AppSliderGroup,
    scroll: ScrollView<AppMsg>,
}

impl ToolSettingsPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting(_))),
            scroll: ScrollView::new(scroll_keys::TOOL_SETTINGS),
        }
    }
}

impl PanelView for ToolSettingsPanel {
    fn panel(&self) -> Panel {
        Panel::ToolSettings
    }

    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_TOOL_SETTINGS
    }

    fn scroll_view(&self) -> Option<&ScrollView<AppMsg>> {
        Some(&self.scroll)
    }

    fn scroll_view_mut(&mut self) -> Option<&mut ScrollView<AppMsg>> {
        Some(&mut self.scroll)
    }

    fn slider_group(&self) -> Option<&AppSliderGroup> {
        Some(&self.sliders)
    }

    fn slider_group_mut(&mut self) -> Option<&mut AppSliderGroup> {
        Some(&mut self.sliders)
    }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let count = ctx.snapshot.brush.tool_settings.len() + ctx.snapshot.brush.tool_extra.len();
        let h = ctx.theme.panel_content_inset * 2.0 + count as f32 * ctx.theme.tool_settings_measure_row_height;
        (
            h,
            Some(PanelScrollMeasurement {
                fixed_height: 0.0,
                unit_height: 0.0,
            }),
        )
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        paint_tool_settings_panel(ctx, body);
    }
}

enum ToolSettingsRow<'a> {
    Heading(&'a str),
    Setting(&'a ToolSetting),
    Choice {
        label: &'a str,
        labeled: bool,
        segmented: bool,
        items: &'a [layer_ui::ToolSetItem],
    },
    CheckItem(&'a layer_ui::ToolSetItem),
    Gradient(&'a layer_ui::PropertyControl),
    Action(&'a layer_ui::CommandState),
}

impl ToolSettingsRow<'_> {
    fn height(&self, theme: &UiTheme) -> f32 {
        match self {
            Self::Heading(_) => theme.tool_settings_heading_height,
            Self::Setting(_) => theme.tool_settings_slider_height,
            Self::Choice { labeled, segmented, .. } => {
                if *labeled && *segmented { theme.tool_settings_segmented_height } else { theme.tool_settings_choice_height }
            }
            Self::CheckItem(_) | Self::Action(_) => theme.tool_settings_check_height,
            Self::Gradient(_) => theme.tool_settings_gradient_height,
        }
    }
}

fn push_tool_option_rows<'a>(rows: &mut Vec<ToolSettingsRow<'a>>, opt: &'a ToolOption) {
    match opt {
        ToolOption::Numeric(setting) => rows.push(ToolSettingsRow::Setting(setting)),
        ToolOption::Range { bounds, .. } => rows.extend(bounds.iter().map(ToolSettingsRow::Setting)),
        ToolOption::Choice { label, segmented, labeled, items, .. } => rows.push(ToolSettingsRow::Choice {
            label: label.as_ref(),
            labeled: *labeled,
            segmented: *segmented,
            items: items.as_slice(),
        }),
        ToolOption::Checklist { items, .. } => rows.extend(items.iter().take(4).map(ToolSettingsRow::CheckItem)),
        ToolOption::Gradient(control) => rows.push(ToolSettingsRow::Gradient(control)),
        ToolOption::Action { state, .. } => rows.push(ToolSettingsRow::Action(state)),
    }
}

pub fn paint_tool_settings_panel(ctx: &mut PanelContentContext<'_>, body: Rect) {
    if body.width < 24.0 || body.height < 24.0 {
        return;
    }
    let theme = *ctx.theme;
    let pad = theme.pad_tool_settings;
    let inner_w = (body.width - pad * 2.0).max(16.0);
    let viewport = Rect::new(body.x + pad, body.y + pad, inner_w, (body.height - pad * 2.0).max(8.0));

    let settings = &ctx.snapshot.brush.tool_settings;
    let extra = &ctx.snapshot.brush.tool_extra;
    let row_gap = theme.gap_sm;

    let mut rows: Vec<ToolSettingsRow<'_>> = Vec::with_capacity(settings.len() + extra.len() + 8);
    for opt in extra.iter().filter(|o| o.anchor().is_none()) {
        push_tool_option_rows(&mut rows, opt);
    }
    let mut current_group = "";
    for setting in settings {
        if current_group != setting.group_id {
            current_group = setting.group_id;
            for opt in extra {
                if let ToolOption::Choice { before: Some(id), heading: Some(text), .. } = opt {
                    if *id == setting.id {
                        rows.push(ToolSettingsRow::Heading(text.as_ref()));
                        push_tool_option_rows(&mut rows, opt);
                    }
                }
            }
            let beside = extra.iter().find(|opt| matches!(opt, ToolOption::Choice { beside: Some(id), .. } if *id == setting.id));
            if !current_group.is_empty() {
                let title = beside.map_or(setting.group.as_ref(), |opt| match opt {
                    ToolOption::Choice { label, .. } => label.as_ref(),
                    _ => setting.group.as_ref(),
                });
                rows.push(ToolSettingsRow::Heading(title));
            }
            for opt in extra {
                if let ToolOption::Choice { before: Some(id), heading: None, .. } = opt {
                    if *id == setting.id {
                        push_tool_option_rows(&mut rows, opt);
                    }
                }
            }
            if let Some(opt) = beside {
                push_tool_option_rows(&mut rows, opt);
            }
        }
        rows.push(ToolSettingsRow::Setting(setting));
    }

    let mut y_offsets: Vec<(f32, f32)> = Vec::with_capacity(rows.len());
    let mut cursor_y = 0.0_f32;
    for row in &rows {
        let h = row.height(&theme);
        y_offsets.push((cursor_y, h));
        cursor_y += h + row_gap;
    }
    let content_h = cursor_y.max(viewport.height);
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::TOOL_SETTINGS, viewport, content_h);
    let (vis_min, vis_max) = (scroll_y - 80.0, scroll_y + viewport.height + 80.0);

    for (row, (rel_y, h)) in rows.iter().zip(y_offsets.iter()) {
        if rel_y + h < vis_min || *rel_y > vis_max {
            continue;
        }
        let r = Rect::new(viewport.x, viewport.y + *rel_y, viewport.width, *h);
        match row {
            ToolSettingsRow::Heading(title) => {
                let text_r = Rect::new(r.x, r.y + 3.0, r.width, theme.line_height_sm);
                ctx.record(ElementKind::TextRun, text_r, Some(title));
                ctx.text(*title, text_r, theme.font_caption, ctx.colors.secondary_text, theme.weight_semibold, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
            }
            ToolSettingsRow::Setting(setting) => {
                paint_numeric_slider(ctx, NumericSliderProps { id: SliderId::ToolSetting(setting.id), label: setting.label.as_ref(), numeric: &setting.numeric, base_value: setting.value, rect: r, target: PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y) });
            }
            ToolSettingsRow::Choice { label, labeled, segmented, items } => {
                let count = items.len().max(1);
                if *labeled && *segmented {
                    let btn_sz = theme.tool_settings_seg_btn_size;
                    let btn_gap = theme.gap_xs;
                    let seg_total_w = (count as f32 * btn_sz + count.saturating_sub(1) as f32 * btn_gap).min(r.width * 0.65);
                    let eff_btn_w = ((seg_total_w - count.saturating_sub(1) as f32 * btn_gap) / count as f32).max(18.0);
                    let label_r = Rect::new(r.x, r.y + (r.height - theme.line_height_md) * 0.5, (r.width - seg_total_w - theme.gap_md).max(24.0), theme.line_height_md);
                    ctx.record(ElementKind::TextRun, label_r, Some(label));
                    ctx.label(*label, label_r, theme.font_body, ctx.colors.text, scroll_tx, scroll_clip);
                    let seg_x0 = r.max_x() - seg_total_w;
                    for (ci, item) in items.iter().enumerate() {
                        let sr = Rect::new(seg_x0 + ci as f32 * (eff_btn_w + btn_gap), r.y + (r.height - btn_sz) * 0.5, eff_btn_w, btn_sz);
                        let fill = if item.selected { ctx.colors.accent } else { ctx.colors.control_fill };
                        let fg = if item.selected { ctx.colors.accent_fg } else { ctx.colors.text };
                        ctx.record(ElementKind::Toggle, sr, Some(item.label.as_ref()));
                        ctx.quad(sr, theme.radius_md, fill, scroll_tx, scroll_clip);
                        if !item.icon.is_empty() {
                            let isz = theme.icon_sm.min(sr.width - theme.gap_sm).max(theme.icon_xs);
                            let ir = Rect::new(sr.x + (sr.width - isz) * 0.5, sr.y + (sr.height - isz) * 0.5, isz, isz);
                            ctx.record(ElementKind::Icon, ir, Some(item.icon));
                            ctx.icon(ir, item.icon, fg, scroll_tx, scroll_clip);
                        } else {
                            let tr = Rect::new(sr.x + theme.gap_xs, sr.y + theme.pad_compact, (sr.width - theme.gap_sm).max(6.0), theme.line_height_sm);
                            ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
                            ctx.text(item.label.as_ref(), tr, theme.font_xs, fg, theme.weight_regular, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
                        }
                        if item.enabled {
                            ctx.push_scrolled_action_hit(sr, viewport, scroll_id, scroll_y, item.action.clone());
                        }
                    }
                } else {
                    let label_r = Rect::new(r.x, r.y, r.width, theme.line_height_sm);
                    ctx.record(ElementKind::TextRun, label_r, Some(label));
                    ctx.label(*label, label_r, theme.font_caption, ctx.colors.secondary_text, scroll_tx, scroll_clip);
                    let seg_w = (r.width - count.saturating_sub(1) as f32 * theme.gap_sm) / count as f32;
                    for (ci, item) in items.iter().enumerate() {
                        let sr = Rect::new(r.x + ci as f32 * (seg_w + theme.gap_sm), r.y + theme.line_height_lg, seg_w, 22.0);
                        let fill = if item.selected { ctx.colors.accent } else { ctx.colors.control_fill };
                        let fg = if item.selected { ctx.colors.accent_fg } else { ctx.colors.text };
                        ctx.record(ElementKind::Toggle, sr, Some(item.label.as_ref()));
                        ctx.quad(sr, theme.radius_md, fill, scroll_tx, scroll_clip);
                        let tr = Rect::new(sr.x + theme.gap_sm, sr.y + theme.gap_sm, (sr.width - theme.gap_lg).max(6.0), theme.line_height_sm);
                        ctx.text(item.label.as_ref(), tr, theme.font_sm, fg, theme.weight_regular, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
                        if item.enabled {
                            ctx.push_scrolled_action_hit(sr, viewport, scroll_id, scroll_y, item.action.clone());
                        }
                    }
                }
            }
            ToolSettingsRow::CheckItem(item) => {
                ctx.record(ElementKind::Toggle, r, Some(item.label.as_ref()));
                ctx.record(ElementKind::TextRun, r, Some(item.label.as_ref()));
                ctx.selectable_quad(r, theme.radius_md, item.selected, theme.border_standard, scroll_tx, scroll_clip);
                let tr = Rect::new(r.x + theme.gap_lg, r.y + theme.pad_compact, (r.width - 16.0).max(8.0), theme.line_height_lg);
                ctx.label(item.label.as_ref(), tr, theme.font_body, ctx.colors.text, scroll_tx, scroll_clip);
                if item.enabled {
                    ctx.push_scrolled_action_hit(r, viewport, scroll_id, scroll_y, item.action.clone());
                }
            }
            ToolSettingsRow::Gradient(control) => {
                let bar_r = Rect::new(r.x, r.y + theme.line_height_lg, r.width, theme.line_height_title);
                let lr = Rect::new(r.x, r.y, r.width, theme.line_height_sm);
                ctx.record(ElementKind::CustomDrawing, bar_r, None);
                ctx.record(ElementKind::TextRun, lr, Some(control.label.as_str()));
                ctx.label(control.label.as_str(), lr, theme.font_caption, ctx.colors.secondary_text, scroll_tx, scroll_clip);
                let default_grad = GradientDefinition::default();
                let grad = match &control.value { EffectValue::Gradient(g) => g, _ => &default_grad };
                paint_gradient_bar_def(ctx, bar_r, Radii::uniform(theme.control_radius), grad, None, scroll_tx, scroll_clip);
            }
            ToolSettingsRow::Action(state) => {
                ctx.record(ElementKind::Button, r, Some(state.label.as_ref()));
                ctx.record(ElementKind::TextRun, r, Some(state.label.as_ref()));
                ctx.selectable_quad(r, theme.radius_md, state.selected, theme.border_standard, scroll_tx, scroll_clip);
                let tr = Rect::new(r.x + theme.gap_lg, r.y + theme.pad_compact, (r.width - 16.0).max(8.0), theme.line_height_lg);
                let col = if state.enabled { ctx.colors.text } else { ctx.colors.secondary_text };
                ctx.label(state.label.as_ref(), tr, theme.font_body, col, scroll_tx, scroll_clip);
                if state.enabled {
                    ctx.push_scrolled_action_hit(r, viewport, scroll_id, scroll_y, UiAction::Invoke { command: state.id });
                }
            }
        }
    }
}
