use ctk::{
    Checkbox, Flex, Interaction, Main, ScrollView, SegmentedControl, SegmentedItem, SliderGroup,
    Span, Update, place,
};
use ctk_scene::{Radii, Rect, Size, TextAlign};
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{Panel, PanelScrollMeasurement, ToolOption, ToolSetting, UiAction};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::tool_settings::*;
use layer_ui_kit::{CapyCheckbox, CapyClass};

use crate::SliderId;
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule,
    dispatch_standard_panel_event,
};

const POLICY_SCROLL_OVERSCAN: f32 = 80.0;

pub struct ToolSettingsPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
}

impl ToolSettingsPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting(_))),
            scroll: ScrollView::new(scroll_keys::TOOL_SETTINGS),
        }
    }
}

impl PanelModule for ToolSettingsPanel {
    fn panel(&self) -> Panel { Panel::ToolSettings }
    fn deps(&self) -> PanelDeps { PanelDeps::BRUSH_TOOL_SETTINGS }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let count = ctx.snapshot.brush.tool_settings.len() + ctx.snapshot.brush.tool_extra.len();
        let h = m.spacing.panel_inset * 2.0 + count as f32 * MEASURE_ROW_HEIGHT;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
            return;
        }
        let snapshot = ctx.snapshot;
        let m = ctx.theme.metrics;
        let viewport = place(
            body,
            Span::inset(PAD, MIN_VIEWPORT_WIDTH),
            Span::inset(PAD, MIN_VIEWPORT_HEIGHT),
        );

        let settings = &snapshot.brush.tool_settings;
        let extra = &snapshot.brush.tool_extra;
        let row_gap = m.spacing.sm;

        let mut rows: Vec<ToolSettingsRow<'_>> = Vec::with_capacity(settings.len() + extra.len() + 8);
        for opt in extra.iter().filter(|o| o.anchor().is_none()) {
            push_tool_option_rows(&mut rows, opt);
        }
        let mut current_group = "";
        for setting in settings {
            if current_group != setting.group_id {
                current_group = setting.group_id;
                for opt in extra {
                    if let ToolOption::Choice { before: Some(id), heading: Some(text), .. } = opt
                        && *id == setting.id
                    {
                        rows.push(ToolSettingsRow::Heading(text.as_ref()));
                        push_tool_option_rows(&mut rows, opt);
                    }
                }
                let beside = extra.iter().find(|opt| {
                    matches!(opt, ToolOption::Choice { beside: Some(id), .. } if *id == setting.id)
                });
                if !current_group.is_empty() {
                    let title = beside.map_or(setting.group.as_ref(), |opt| match opt {
                        ToolOption::Choice { label, .. } => label.as_ref(),
                        _ => setting.group.as_ref(),
                    });
                    rows.push(ToolSettingsRow::Heading(title));
                }
                for opt in extra {
                    if let ToolOption::Choice { before: Some(id), heading: None, .. } = opt
                        && *id == setting.id
                    {
                        push_tool_option_rows(&mut rows, opt);
                    }
                }
                if let Some(opt) = beside {
                    push_tool_option_rows(&mut rows, opt);
                }
            }
            rows.push(ToolSettingsRow::Setting(setting));
        }

        let column = rows
            .iter()
            .fold(Flex::column().gap(row_gap), |f, row| f.slot(Main::Fixed(row.height()), Span::FILL));
        let content_h = if rows.is_empty() {
            0.0
        } else {
            column.arrange(Size::new(viewport.width, f32::INFINITY)).2 + row_gap
        };
        ctx.with_scroll(scroll_keys::TOOL_SETTINGS, viewport, content_h, |ctx, scope| {
            let scroll_y = scope.offset_y;
            let column = column.window(
                scroll_y - POLICY_SCROLL_OVERSCAN,
                scroll_y + viewport.height + POLICY_SCROLL_OVERSCAN,
            );

            for (idx, r) in column.place(viewport) {
                match &rows[idx] {
                    ToolSettingsRow::Heading(title) => {
                        let text_r = place(
                            r,
                            Span::FILL,
                            Span::start(HEADING_TOP_OFFSET, m.typography.sm.line_height),
                        );
                        ctx.text(text_r, title, TextRole::SectionHeading, TextAlign::Start);
                    }
                    ToolSettingsRow::Setting(s) => {
                        let id = SliderId::ToolSetting(s.id);
                        ctx.numeric_slider(id, s.label.as_ref(), &s.numeric, s.value, r);
                    }
                    ToolSettingsRow::Choice { label, labeled, segmented, items } => {
                        let count = items.len().max(1);
                        if *labeled && *segmented {
                            let btn_sz = SEG_BTN_SIZE;
                            let btn_gap = m.spacing.xs;
                            let seg_total_w = (count as f32 * btn_sz
                                + count.saturating_sub(1) as f32 * btn_gap)
                                .min(r.width * LABELED_SEG_MAX_RATIO);
                            let lh = m.typography.body.line_height;
                            let label_r = Rect::new(
                                r.x,
                                r.y + (r.height - lh) * 0.5,
                                (r.width - seg_total_w - m.spacing.md)
                                    .max(LABELED_SEG_LABEL_MIN_WIDTH),
                                lh,
                            );
                            ctx.text(label_r, label, TextRole::Body, TextAlign::Start);
                            let seg_r = Rect::new(
                                r.max_x() - seg_total_w,
                                r.y + (r.height - btn_sz) * 0.5,
                                seg_total_w,
                                btn_sz,
                            );
                            paint_segmented_choices(ctx, seg_r, items, true);
                        } else {
                            let sm_h = m.typography.sm.line_height;
                            let label_r = place(r, Span::FILL, Span::start(0.0, sm_h));
                            ctx.text(label_r, label, TextRole::CaptionSecondary, TextAlign::Start);
                            let seg_r = Rect::new(
                                r.x,
                                r.y + m.typography.label.line_height,
                                r.width,
                                CHOICE_SEG_HEIGHT,
                            );
                            paint_segmented_choices(ctx, seg_r, items, false);
                        }
                    }
                    ToolSettingsRow::CheckItem(item) => {
                        let label = item.label.as_ref();
                        let state = if item.enabled {
                            ctx.interaction_for_action(&item.action, None)
                        } else {
                            Interaction::DISABLED
                        };
                        Checkbox {
                            class: CapyCheckbox::Standard,
                            rect: r,
                            checked: item.selected,
                            label: Some(label),
                            state,
                        }
                        .paint(&mut ctx.paint, ctx.theme);
                        ctx.record(ElementKind::Toggle, r, Some(label));
                        ctx.record(ElementKind::TextRun, r, Some(label));
                        if item.enabled {
                            ctx.push_action_hit(r, item.action.clone());
                        }
                    }
                    ToolSettingsRow::Gradient(control) => {
                        let bar_span =
                            Span::start(m.typography.label.line_height, m.typography.header.line_height);
                        let bar_r = place(r, Span::FILL, bar_span);
                        let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
                        ctx.record(ElementKind::CustomDrawing, bar_r, None);
                        ctx.text(lr, control.label.as_str(), TextRole::CaptionSecondary, TextAlign::Start);
                        let default_grad = GradientDefinition::default();
                        let grad = match &control.value {
                            EffectValue::Gradient(g) => g,
                            _ => &default_grad,
                        };
                        ctx.gradient_bar(bar_r, Radii::uniform(m.radius.control), grad, None);
                    }
                    ToolSettingsRow::Action { state, checkable } => {
                        let label = state.label.as_ref();
                        let action = UiAction::Invoke { command: state.id };
                        let live = if state.enabled {
                            ctx.interaction_for_action(&action, None)
                        } else {
                            Interaction::DISABLED
                        };
                        if *checkable {
                            Checkbox {
                                class: CapyCheckbox::Standard,
                                rect: r,
                                checked: state.selected,
                                label: Some(label),
                                state: live,
                            }
                            .paint(&mut ctx.paint, ctx.theme);
                            ctx.record(ElementKind::Toggle, r, Some(label));
                            ctx.record(ElementKind::TextRun, r, Some(label));
                        } else {
                            let btn_state = live.with(Interaction::SELECTED, state.selected);
                            ctx.control_button(r, label, r, true, btn_state);
                        }
                        if state.enabled {
                            ctx.push_action_hit(r, action);
                        }
                    }
                }
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), event)
    }
}

fn paint_segmented_choices(
    ctx: &mut PanelContentContext<'_>,
    rect: Rect,
    items: &[layer_ui::ToolSetItem],
    use_icons: bool,
) {
    ctx.record(ElementKind::Segmented, rect, None);
    let seg_items: Vec<SegmentedItem<'_>> = items
        .iter()
        .map(|item| {
            let state = if item.enabled {
                ctx.interaction_for_action(&item.action, None)
            } else {
                Interaction::DISABLED
            };
            let icon = (use_icons && !item.icon.is_empty()).then_some(item.icon);
            SegmentedItem {
                label: icon.is_none().then_some(item.label.as_ref()),
                icon,
                selected: item.selected,
                state,
            }
        })
        .collect();
    let mut item_rects = Vec::with_capacity(items.len());
    SegmentedControl { class: CapyClass, rect, items: &seg_items }.paint(
        &mut ctx.paint,
        ctx.theme,
        |idx, sr, _| item_rects.push((idx, sr)),
    );
    for (idx, sr) in item_rects {
        let item = &items[idx];
        ctx.record(ElementKind::Toggle, sr, Some(item.label.as_ref()));
        if use_icons && !item.icon.is_empty() {
            ctx.record(ElementKind::Icon, sr, Some(item.icon));
        } else {
            ctx.record(ElementKind::TextRun, sr, Some(item.label.as_ref()));
        }
        if item.enabled {
            ctx.push_action_hit(sr, item.action.clone());
        }
    }
}

enum ToolSettingsRow<'a> {
    Heading(&'a str),
    Setting(&'a ToolSetting),
    Choice { label: &'a str, labeled: bool, segmented: bool, items: &'a [layer_ui::ToolSetItem] },
    CheckItem(&'a layer_ui::ToolSetItem),
    Gradient(&'a layer_ui::PropertyControl),
    Action { state: &'a layer_ui::CommandState, checkable: bool },
}

impl ToolSettingsRow<'_> {
    fn height(&self) -> f32 {
        match self {
            Self::Heading(_) => HEADING_HEIGHT,
            Self::Setting(_) => SLIDER_HEIGHT,
            Self::Choice { labeled, segmented, .. } => {
                if *labeled && *segmented { SEGMENTED_HEIGHT } else { CHOICE_HEIGHT }
            }
            Self::CheckItem(_) | Self::Action { .. } => CHECK_HEIGHT,
            Self::Gradient(_) => GRADIENT_HEIGHT,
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
        ToolOption::Checklist { items, .. } => {
            rows.extend(items.iter().take(4).map(ToolSettingsRow::CheckItem));
        }
        ToolOption::Gradient(control) => rows.push(ToolSettingsRow::Gradient(control)),
        ToolOption::Action { state, checkable } => {
            rows.push(ToolSettingsRow::Action { state, checkable: *checkable });
        }
    }
}
