use accesskit::{NodeId, Role};
use ctk::a11y::focusable_node;
use ctk::{Interaction, PointerPhase, ScrollView, SliderGroup, ToggleSwitch, Update};
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign};
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{
    ContactPhase, CurveEditorAction, CurveEditorTarget, EffectAction, LayerAction, MessageId,
    Panel, PanelScrollMeasurement, PropertyKind, UiAction,
};
use layer_ui_kit::CapyClass;
use layer_ui_kit::components::charts::paint_curve_plot;
use layer_ui_kit::components::controls::{TextRole, paint_property_color_swatch};
use layer_ui_kit::metrics::properties::*;

use crate::SliderId;
use crate::a11y::CURVE_PLOT_BASE;
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, scroll_keys};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, handle_scroll_view_pointer, handle_scrollbar_pointer,
    handle_slider_group_pointer, srgb_from_rgb_color,
};

struct CurveDrag {
    layer_id: u64,
    key: String,
    epoch: u64,
    rect: Rect,
}

impl CurveDrag {
    fn contact_msg(&self, phase: ContactPhase, point: [f32; 2]) -> AppIntent {
        AppIntent::Ui(UiAction::CurveEditor {
            target: CurveEditorTarget::Effect { layer: self.layer_id, key: self.key.clone() },
            action: CurveEditorAction::Contact {
                epoch: self.epoch,
                phase,
                point,
                extent: [self.rect.width.max(1.0), self.rect.height.max(1.0)],
            },
        })
    }

    fn local_point(&self, pos: [f32; 2]) -> [f32; 2] {
        [pos[0] - self.rect.x, pos[1] - self.rect.y]
    }
}

pub struct PropertiesPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
    curve_drag: Option<CurveDrag>,
}

impl PropertiesPanel {
    pub fn new() -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| {
                matches!(id, SliderId::LayerOpacity(_) | SliderId::LayerProperty { .. })
            }),
            scroll: ScrollView::new(scroll_keys::PROPERTIES),
            curve_drag: None,
        }
    }

    pub(crate) fn has_extra_interaction(&self) -> bool { self.curve_drag.is_some() }

    fn cancel_curve_drag(&mut self) -> Update<AppIntent> {
        let Some(drag) = self.curve_drag.take() else { return Update::ignored() };
        Update::intent(drag.contact_msg(ContactPhase::Cancel, [0.0, 0.0])).with_release()
    }
}

impl PanelModule for PropertiesPanel {
    fn panel(&self) -> Panel { Panel::Properties }
    fn deps(&self) -> PanelDeps { PanelDeps::DOCUMENT_PROPERTIES }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let rows_h: f32 = ctx
            .snapshot
            .document
            .layer_properties
            .controls
            .iter()
            .map(|c| match c.kind {
                PropertyKind::Number { .. } => NUMBER_MEASURE_HEIGHT,
                PropertyKind::Curve => CURVE_MEASURE_HEIGHT,
                PropertyKind::Gradient => GRADIENT_MEASURE_HEIGHT,
                _ => m.control_height + m.spacing.md,
            })
            .sum();
        let h = m.spacing.panel_inset * 2.0
            + MEASURE_TITLE_HEIGHT
            + m.control_height
            + m.spacing.lg
            + rows_h;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE {
            return;
        }
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let inner_w = (body.width - pad * 2.0).max(MIN_VIEWPORT_SIZE);
        let inner_h = (body.height - pad * 2.0).max(MIN_VIEWPORT_SIZE);
        let viewport = Rect::new(body.x + pad, body.y + pad, inner_w, inner_h);
        let snapshot = ctx.snapshot;
        let props = &snapshot.document.layer_properties;
        let controls_h: f32 = props
            .controls
            .iter()
            .map(|c| {
                let sec = if c.section.is_some() { SECTION_HEIGHT } else { 0.0 };
                sec + match c.kind {
                    PropertyKind::Number { .. } => NUMBER_MEASURE_HEIGHT,
                    PropertyKind::Curve => CURVE_ROW_HEIGHT,
                    PropertyKind::Gradient => GRADIENT_ROW_HEIGHT,
                    _ => m.control_height + m.spacing.md,
                }
            })
            .sum();
        let row_step = m.control_height + m.spacing.md;
        let has_type_row = !props.layer_type.is_empty() || props.add_filter.is_some();
        let has_action_row = props.pages.len() > 1 || !props.actions.is_empty();
        let header_h = TITLE_ROW_HEIGHT
            + if has_type_row { row_step } else { 0.0 }
            + if has_action_row { row_step } else { 0.0 };
        let content_h = (header_h + controls_h + CONTENT_BOTTOM_PAD).max(viewport.height);

        ctx.with_scroll(scroll_keys::PROPERTIES, viewport, content_h, |ctx, _scope| {
            let mut y = viewport.y;
            let label_h = m.typography.label.line_height;
            let fallback_title =
                snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_PROPERTIES);
            let title = if !props.title.is_empty() {
                props.title.as_str()
            } else if !props.name.is_empty() {
                props.name.as_str()
            } else {
                fallback_title.as_ref()
            };
            let title_r = Rect::new(viewport.x, y, inner_w, m.typography.title.line_height);
            ctx.text(title_r, title, TextRole::Title, TextAlign::Start);
            y += TITLE_ROW_HEIGHT;

            if has_type_row {
                let row_h = m.control_height;
                let btn_w = if props.add_filter.is_some() {
                    (inner_w * ADD_FILTER_WIDTH_RATIO)
                        .clamp(ADD_FILTER_MIN_WIDTH, ADD_FILTER_MAX_WIDTH)
                } else {
                    0.0
                };
                if !props.layer_type.is_empty() {
                    let type_w = (inner_w - btn_w - m.spacing.md).max(LAYER_TYPE_MIN_WIDTH);
                    let type_r = Rect::new(
                        viewport.x,
                        y + m.spacing.pad_compact,
                        type_w,
                        m.typography.header.line_height,
                    );
                    ctx.text(type_r, &props.layer_type, TextRole::CaptionSecondary, TextAlign::Start);
                }
                if let Some(menu) = &props.add_filter {
                    let btn_r = Rect::new(viewport.max_x() - btn_w, y, btn_w, row_h);
                    ctx.menu_button(
                        btn_r,
                        Some("layer-add-filter-symbolic"),
                        menu.title.as_str(),
                        None,
                    );
                }
                y += row_h + m.spacing.md;
            }

            if has_action_row {
                let row_h = m.control_height;
                let mut x = viewport.x;
                if props.pages.len() > 1 {
                    let label = props
                        .page
                        .as_deref()
                        .and_then(|id| props.pages.iter().find(|p| p.id == id))
                        .or_else(|| props.pages.first())
                        .map_or("", |p| p.label.as_str());
                    let pw = (inner_w * PAGE_MENU_WIDTH_RATIO)
                        .clamp(PAGE_MENU_MIN_WIDTH, PAGE_MENU_MAX_WIDTH);
                    ctx.menu_button(Rect::new(x, y, pw, row_h), None, label, None);
                    x += pw + m.spacing.sm;
                }
                for act in &props.actions {
                    let aw = (act.label.len() as f32 * ACTION_BTN_CHAR_WIDTH + ACTION_BTN_PAD_X)
                        .clamp(ACTION_BTN_MIN_WIDTH, ACTION_BTN_MAX_WIDTH);
                    if x + aw > viewport.max_x() {
                        break;
                    }
                    let ar = Rect::new(x, y, aw, row_h);
                    let tr = Rect::new(
                        ar.x + m.spacing.md,
                        ar.y + m.spacing.md,
                        (ar.width - m.spacing.md * 2.0).max(ACTION_BTN_TEXT_MIN_WIDTH),
                        label_h,
                    );
                    let action = UiAction::Effect { action: act.action.clone() };
                    let btn_state = ctx.interaction_for_action(&action, None);
                    ctx.control_button(ar, act.label.as_str(), tr, true, btn_state);
                    ctx.push_action_hit(ar, action);
                    x += aw + m.spacing.sm;
                }
                y += row_h + m.spacing.md;
            }

            let mut last_section: Option<&str> = None;
            let layer_id = props.layer.unwrap_or(0);
            let mut curve_seq = 0;
            for control in &props.controls {
                if let Some(sec) = control.section.as_deref()
                    && last_section != Some(sec)
                {
                    last_section = Some(sec);
                    let sr = Rect::new(viewport.x, y + m.spacing.xs, inner_w, label_h);
                    ctx.text(sr, sec, TextRole::SectionHeading, TextAlign::Start);
                    y += SECTION_HEIGHT;
                }
                match &control.kind {
                    PropertyKind::Number { numeric } => {
                        let value = match control.value { EffectValue::Number(v) => v, _ => 0.0 };
                        let slider_id = if control.key == "opacity" {
                            SliderId::LayerOpacity(layer_id)
                        } else {
                            SliderId::LayerProperty { layer: layer_id, key: control.key.clone() }
                        };
                        let rect = Rect::new(viewport.x, y, inner_w, NUMBER_ROW_HEIGHT);
                        ctx.numeric_slider(slider_id, control.label.as_str(), numeric, value, rect);
                        y += NUMBER_ROW_HEIGHT + m.spacing.sm;
                    }
                    PropertyKind::Toggle => {
                        let row_h = m.control_height;
                        let on = matches!(control.value, EffectValue::Toggle(true));
                        let lw = (inner_w - TOGGLE_TRAIL_RESERVE).max(TOGGLE_LABEL_MIN_WIDTH);
                        let lr = Rect::new(viewport.x, y + m.spacing.md, lw, label_h);
                        ctx.text(lr, control.label.as_str(), TextRole::Body, TextAlign::Start);
                        let sw_r = Rect::new(
                            viewport.max_x() - m.prop_toggle_width,
                            y + (row_h - m.prop_toggle_height) * 0.5,
                            m.prop_toggle_width,
                            m.prop_toggle_height,
                        );
                        let action = (!control.disabled && layer_id != 0).then(|| {
                            UiAction::Effect {
                                action: EffectAction::Set {
                                    layer: layer_id,
                                    key: control.key.clone(),
                                    value: EffectValue::Toggle(!on),
                                },
                            }
                        });
                        let live = action
                            .as_ref()
                            .map_or(Interaction::NONE, |a| ctx.interaction_for_action(a, None));
                        let state = live.with(Interaction::DISABLED, control.disabled);
                        ToggleSwitch { class: CapyClass, rect: sw_r, on, state }
                            .paint(&mut ctx.paint, ctx.theme);
                        ctx.record(ElementKind::Toggle, sw_r, None);
                        if let Some(action) = action {
                            ctx.push_action_hit(sw_r, action);
                        }
                        y += row_h + m.spacing.md;
                    }
                    PropertyKind::Choice { options } => {
                        let row_h = m.control_height;
                        let idx = match control.value { EffectValue::Choice(i) => i as usize, _ => 0 };
                        let chosen =
                            options.get(idx).or_else(|| options.first()).map_or("", |s| s.as_ref());
                        let label_w = (inner_w * CHOICE_LABEL_RATIO)
                            .clamp(CHOICE_LABEL_MIN_WIDTH, CHOICE_LABEL_MAX_WIDTH);
                        let lr = Rect::new(viewport.x, y + m.spacing.md, label_w, label_h);
                        ctx.text(lr, control.label.as_str(), TextRole::Body, TextAlign::Start);
                        let dd_r = Rect::new(
                            viewport.x + label_w + m.spacing.sm,
                            y,
                            (inner_w - label_w - m.spacing.sm).max(CHOICE_MENU_MIN_WIDTH),
                            row_h,
                        );
                        let next_idx = if options.is_empty() { 0 } else { (idx + 1) % options.len() };
                        let action = (!control.disabled && layer_id != 0 && options.len() > 1).then(|| {
                            if control.key == "blend" {
                                let blend = layer_core::LayerBlend::ALL
                                    .get(next_idx)
                                    .copied()
                                    .unwrap_or(layer_core::LayerBlend::Normal);
                                let action = LayerAction::Blend { id: layer_id, value: blend.code() };
                                UiAction::Layer { action }
                            } else {
                                UiAction::Effect {
                                    action: EffectAction::Set {
                                        layer: layer_id,
                                        key: control.key.clone(),
                                        value: EffectValue::Choice(next_idx as u32),
                                    },
                                }
                            }
                        });
                        ctx.menu_button(dd_r, None, chosen, action);
                        y += row_h + m.spacing.md;
                    }
                    PropertyKind::Color { .. } => {
                        let row_h = m.control_height;
                        let lw = (inner_w - COLOR_TRAIL_RESERVE).max(COLOR_LABEL_MIN_WIDTH);
                        let lr = Rect::new(viewport.x, y + m.spacing.md, lw, label_h);
                        ctx.text(lr, control.label.as_str(), TextRole::Body, TextAlign::Start);
                        let sw_r = Rect::new(
                            viewport.max_x() - SWATCH_WIDTH,
                            y + m.spacing.xs,
                            SWATCH_WIDTH,
                            row_h - m.spacing.sm,
                        );
                        let color = match control.value {
                            EffectValue::Color(c) => Some(srgb_from_rgb_color(c)),
                            _ => None,
                        };
                        paint_property_color_swatch(&mut ctx.paint, ctx.theme, sw_r, color);
                        ctx.record(ElementKind::Button, sw_r, None);
                        y += row_h + m.spacing.md;
                    }
                    PropertyKind::Curve => {
                        let plot_r = Rect::new(viewport.x, y, inner_w, CURVE_PLOT_HEIGHT);
                        paint_curve_plot(&mut ctx.paint, ctx.theme, plot_r, control.plot.as_slice());
                        ctx.record(ElementKind::CustomDrawing, plot_r, None);
                        if !control.disabled && layer_id != 0 {
                            let epoch = control.curve.as_ref().map_or(0, |c| c.epoch);
                            let part = PanelPart::CurvePlot {
                                layer_id,
                                key: control.key.clone(),
                                label: control.label.clone(),
                                epoch,
                            };
                            if let Some(world_r) =
                                ctx.push_part_cursor(plot_r, CursorIcon::Crosshair, part)
                            {
                                ctx.declare(None, NodeId(CURVE_PLOT_BASE + curve_seq), || {
                                    focusable_node(
                                        Role::Canvas,
                                        format!("property-{}-curve", control.key),
                                        control.label.as_str(),
                                        world_r,
                                    )
                                });
                                curve_seq += 1;
                            }
                        }
                        let lr = Rect::new(viewport.x, plot_r.max_y() + m.spacing.sm, inner_w, label_h);
                        ctx.text(lr, control.label.as_str(), TextRole::CaptionSecondary, TextAlign::Start);
                        y += CURVE_ROW_HEIGHT;
                    }
                    PropertyKind::Gradient => {
                        let bar_r = Rect::new(viewport.x, y, inner_w, GRADIENT_BAR_HEIGHT);
                        let default_grad = GradientDefinition::default();
                        let grad = match &control.value {
                            EffectValue::Gradient(g) => g,
                            _ => &default_grad,
                        };
                        let selected = control.gradient.as_ref().map(|g| g.selected);
                        ctx.gradient_bar(bar_r, Radii::uniform(m.radius.control), grad, selected);
                        ctx.record(ElementKind::CustomDrawing, bar_r, None);
                        let lr =
                            Rect::new(viewport.x, bar_r.max_y() + GRADIENT_LABEL_GAP, inner_w, label_h);
                        ctx.text(lr, control.label.as_str(), TextRole::Caption, TextAlign::Start);
                        y += GRADIENT_ROW_HEIGHT;
                    }
                }
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(resp) =
                    handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx)
                {
                    return resp;
                }
                match event.phase {
                    PointerPhase::Down => {
                        if let Some(PanelPart::CurvePlot { layer_id, key, epoch, .. }) = part {
                            let drag = CurveDrag {
                                layer_id: *layer_id,
                                key: key.clone(),
                                epoch: *epoch,
                                rect: hit_rect,
                            };
                            let msg = drag.contact_msg(ContactPhase::Down, drag.local_point(event.pos));
                            self.curve_drag = Some(drag);
                            return Update::intent(msg).with_capture();
                        }
                    }
                    PointerPhase::Move => {
                        if let Some(drag) = self.curve_drag.as_ref() {
                            return Update::intent(
                                drag.contact_msg(ContactPhase::Move, drag.local_point(event.pos)),
                            );
                        }
                    }
                    PointerPhase::Up | PointerPhase::Cancel => {
                        if let Some(drag) = self.curve_drag.take() {
                            let phase = if event.phase == PointerPhase::Cancel {
                                ContactPhase::Cancel
                            } else {
                                ContactPhase::Up
                            };
                            let msg = drag.contact_msg(phase, drag.local_point(event.pos));
                            return Update::intent(msg).with_release();
                        }
                    }
                    PointerPhase::Leave => {}
                }
                if let Some(upd) = handle_scrollbar_pointer(&mut self.scroll, event, part) {
                    return upd;
                }
                handle_scroll_view_pointer(&mut self.scroll, event, part, ctx)
            }
            PanelEvent::Cancel => {
                let mut resp = dispatch_standard_panel_event(
                    Some(&mut self.scroll),
                    Some(&mut self.sliders),
                    PanelEvent::Cancel,
                );
                resp.merge(self.cancel_curve_drag());
                resp
            }
            other => {
                dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), other)
            }
        }
    }
}
