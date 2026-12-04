use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{Panel, PanelScrollMeasurement, ToolOption, ToolSetting, UiAction};
use ctk_scene::{Radii, Rect, Size, TextAlign};
use ctk::{Flex, Grid, Main, ScrollView, SliderGroup, Span, SubtreePaint, place};

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::{
    NumericSliderProps, PaintTarget, PanelContentContext, paint_gradient_bar_def,
    paint_numeric_slider, scroll_keys,
};
use crate::panels::{AppMsg, AppSliderGroup, PanelDeps, PanelMeasureContext, PanelView};
use crate::theme::CapyTokens;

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
        let h = ctx.theme.spacing.panel_inset * 2.0 + count as f32 * ctx.theme.tool_settings_measure_row_height;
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
    fn height(&self, theme: &CapyTokens) -> f32 {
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
    let viewport = place(body, Span::inset(pad, 16.0), Span::inset(pad, 8.0));

    let settings = &ctx.snapshot.brush.tool_settings;
    let extra = &ctx.snapshot.brush.tool_extra;
    let row_gap = theme.spacing.sm;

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

    let column = rows.iter().fold(Flex::column().gap(row_gap), |f, row| f.slot(Main::Fixed(row.height(&theme)), Span::FILL));
    let content_h = if rows.is_empty() { 0.0 } else { column.arrange(Size::new(viewport.width, f32::INFINITY)).2 + row_gap };
    let (scroll_id, scroll_tx, scroll_clip, scroll_y) =
        ctx.begin_vertical_scroll(scroll_keys::TOOL_SETTINGS, viewport, content_h);
    let target = PaintTarget::scrolled(scroll_tx, scroll_clip, scroll_id, scroll_y);
    let column = column.window(scroll_y - 80.0, scroll_y + viewport.height + 80.0);

    for (idx, r) in column.place(viewport) {
        match &rows[idx] {
            ToolSettingsRow::Heading(title) => {
                let text_r = place(r, Span::FILL, Span::start(3.0, theme.typography.sm.line_height));
                ctx.record(ElementKind::TextRun, text_r, Some(title));
                ctx.text(*title, text_r, theme.typography.caption.size, ctx.colors.secondary_text.0, theme.typography.title.weight, TextAlign::Start, Some(1), scroll_tx, scroll_clip);
            }
            ToolSettingsRow::Setting(setting) => {
                paint_numeric_slider(ctx, NumericSliderProps { id: SliderId::ToolSetting(setting.id), label: setting.label.as_ref(), numeric: &setting.numeric, base_value: setting.value, rect: r, target });
            }
            ToolSettingsRow::Choice { label, labeled, segmented, items } => {
                let count = items.len().max(1);
                if *labeled && *segmented {
                    let btn_sz = theme.tool_settings_seg_btn_size;
                    let btn_gap = theme.spacing.xs;
                    let seg_total_w = (count as f32 * btn_sz + count.saturating_sub(1) as f32 * btn_gap).min(r.width * 0.65);
                    let segments = Grid::new(count, btn_sz).gap(btn_gap, 0.0).min_cell(18.0);
                    let label_r = Rect::new(r.x, r.y + (r.height - theme.typography.body.line_height) * 0.5, (r.width - seg_total_w - theme.spacing.md).max(24.0), theme.typography.body.line_height);
                    ctx.record(ElementKind::TextRun, label_r, Some(label));
                    ctx.label(*label, label_r, theme.typography.body.size, ctx.colors.text.0, scroll_tx, scroll_clip);
                    let seg_origin = [r.max_x() - seg_total_w, r.y + (r.height - btn_sz) * 0.5];
                    for (ci, item) in items.iter().enumerate() {
                        let sr = segments.cell(seg_total_w, ci).translate(seg_origin[0], seg_origin[1]);
                        let fill = if item.selected { ctx.colors.accent.0 } else { ctx.colors.control_fill.0 };
                        let fg = if item.selected { ctx.colors.accent_fg.0 } else { ctx.colors.text.0 };
                        ctx.record(ElementKind::Toggle, sr, Some(item.label.as_ref()));
                        ctx.quad(sr, theme.radius.md, fill, scroll_tx, scroll_clip);
                        if !item.icon.is_empty() {
                            let isz = theme.icon.sm.min(sr.width - theme.spacing.sm).max(theme.icon.xs);
                            let ir = place(sr, Span::Center { size: isz }, Span::Center { size: isz });
                            ctx.record(ElementKind::Icon, ir, Some(item.icon));
                            ctx.icon(ir, item.icon, fg, scroll_tx, scroll_clip);
                        } else {
                            let tr = place(sr, Span::Fill { before: theme.spacing.xs, after: theme.spacing.sm - theme.spacing.xs, min: 6.0 }, Span::start(theme.spacing.pad_compact, theme.typography.sm.line_height));
                            ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref()));
                            ctx.text(item.label.as_ref(), tr, theme.typography.xs.size, fg, theme.typography.body.weight, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
                        }
                        if item.enabled {
                            ctx.push_scrolled_action_hit(sr, viewport, scroll_id, scroll_y, item.action.clone());
                        }
                    }
                } else {
                    let label_r = place(r, Span::FILL, Span::start(0.0, theme.typography.sm.line_height));
                    ctx.record(ElementKind::TextRun, label_r, Some(label));
                    ctx.label(*label, label_r, theme.typography.caption.size, ctx.colors.secondary_text.0, scroll_tx, scroll_clip);
                    let segments = Grid::new(count, 22.0).gap(theme.spacing.sm, 0.0);
                    for (ci, item) in items.iter().enumerate() {
                        let sr = segments.cell(r.width, ci).translate(r.x, r.y + theme.typography.label.line_height);
                        let fill = if item.selected { ctx.colors.accent.0 } else { ctx.colors.control_fill.0 };
                        let fg = if item.selected { ctx.colors.accent_fg.0 } else { ctx.colors.text.0 };
                        ctx.record(ElementKind::Toggle, sr, Some(item.label.as_ref()));
                        ctx.quad(sr, theme.radius.md, fill, scroll_tx, scroll_clip);
                        let tr = place(sr, Span::Fill { before: theme.spacing.sm, after: theme.spacing.lg - theme.spacing.sm, min: 6.0 }, Span::start(theme.spacing.sm, theme.typography.sm.line_height));
                        ctx.text(item.label.as_ref(), tr, theme.typography.sm.size, fg, theme.typography.body.weight, TextAlign::Center, Some(1), scroll_tx, scroll_clip);
                        if item.enabled {
                            ctx.push_scrolled_action_hit(sr, viewport, scroll_id, scroll_y, item.action.clone());
                        }
                    }
                }
            }
            ToolSettingsRow::CheckItem(item) => {
                ctx.record(ElementKind::Toggle, r, Some(item.label.as_ref()));
                ctx.record(ElementKind::TextRun, r, Some(item.label.as_ref()));
                ctx.selectable_quad(r, theme.radius.md, item.selected, theme.border.standard, scroll_tx, scroll_clip);
                ctx.label(item.label.as_ref(), check_label(r, &theme), theme.typography.body.size, ctx.colors.text.0, scroll_tx, scroll_clip);
                if item.enabled {
                    ctx.push_scrolled_action_hit(r, viewport, scroll_id, scroll_y, item.action.clone());
                }
            }
            ToolSettingsRow::Gradient(control) => {
                let bar_r = place(r, Span::FILL, Span::start(theme.typography.label.line_height, theme.typography.header.line_height));
                let lr = place(r, Span::FILL, Span::start(0.0, theme.typography.sm.line_height));
                ctx.record(ElementKind::CustomDrawing, bar_r, None);
                ctx.record(ElementKind::TextRun, lr, Some(control.label.as_str()));
                ctx.label(control.label.as_str(), lr, theme.typography.caption.size, ctx.colors.secondary_text.0, scroll_tx, scroll_clip);
                let default_grad = GradientDefinition::default();
                let grad = match &control.value { EffectValue::Gradient(g) => g, _ => &default_grad };
                paint_gradient_bar_def(ctx, bar_r, Radii::uniform(theme.radius.control), grad, None, scroll_tx, scroll_clip);
            }
            ToolSettingsRow::Action(state) => {
                ctx.record(ElementKind::Button, r, Some(state.label.as_ref()));
                ctx.record(ElementKind::TextRun, r, Some(state.label.as_ref()));
                ctx.selectable_quad(r, theme.radius.md, state.selected, theme.border.standard, scroll_tx, scroll_clip);
                let col = if state.enabled { ctx.colors.text.0 } else { ctx.colors.secondary_text.0 };
                ctx.label(state.label.as_ref(), check_label(r, &theme), theme.typography.body.size, col, scroll_tx, scroll_clip);
                if state.enabled {
                    ctx.push_scrolled_action_hit(r, viewport, scroll_id, scroll_y, UiAction::Invoke { command: state.id });
                }
            }
        }
    }
}

fn check_label(r: Rect, theme: &CapyTokens) -> Rect {
    place(r, Span::Fill { before: theme.spacing.lg, after: 16.0 - theme.spacing.lg, min: 8.0 }, Span::start(theme.spacing.pad_compact, theme.typography.label.line_height))
}
