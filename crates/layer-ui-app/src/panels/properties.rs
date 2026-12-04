use accesskit::{NodeId, Role};
use ctk::a11y::focusable_node;
use ctk::{
    Interaction, PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, SliderGroup, ToggleSwitch,
    Update, hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign};
use layer_core::{EffectValue, GradientDefinition, LayerBlend};
use layer_ui::{
    ContactPhase, CurveEditorAction, CurveEditorTarget, EffectAction, LayerAction, MessageId,
    Panel, PanelScrollMeasurement, PropertyKind, UiAction,
};
use layer_ui_kit::components::charts::paint_curve_plot;
use layer_ui_kit::components::controls::{TextRole, paint_property_color_swatch};
use layer_ui_kit::metrics::properties::*;
use layer_ui_kit::CapyClass;

use crate::SliderId;
use crate::a11y::CURVE_PLOT_BASE;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, handle_scroll_view_pointer, handle_scrollbar_pointer,
    handle_slider_group_pointer, srgb_from_rgb_color,
};

struct CurveDrag { layer_id: u64, key: String, epoch: u64, rect: Rect }
impl CurveDrag {
    fn contact_msg(&self, phase: ContactPhase, point: [f32; 2]) -> AppIntent {
        AppIntent::Ui(UiAction::CurveEditor {
            target: CurveEditorTarget::Effect { layer: self.layer_id, key: self.key.clone() },
            action: CurveEditorAction::Contact {
                epoch: self.epoch, phase, point,
                extent: [self.rect.width.max(1.0), self.rect.height.max(1.0)],
            },
        })
    }
    fn local(&self, pos: [f32; 2]) -> [f32; 2] { [pos[0] - self.rect.x, pos[1] - self.rect.y] }
}

pub struct PropertiesPanel {
    pub(crate) sliders: AppSliderGroup, pub(crate) scroll: ScrollView<AppIntent>,
    curve_drag: Option<CurveDrag>,
}
impl PropertiesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        let sliders = SliderGroup::with_filter(|id| {
            matches!(id, SliderId::LayerOpacity(_) | SliderId::LayerProperty { .. })
        });
        Self { sliders, scroll: ScrollView::new(scroll_key), curve_drag: None }
    }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.curve_drag.is_some() }
    fn curve_pointer(
        &mut self, event: &PointerEvent, part: Option<&PanelPart>, rect: Rect,
    ) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::CurvePlot { layer_id, key, epoch, .. }) = part else { return None };
                let d = CurveDrag { layer_id: *layer_id, key: key.clone(), epoch: *epoch, rect };
                let msg = d.contact_msg(ContactPhase::Down, d.local(event.pos));
                self.curve_drag = Some(d);
                Some(Update::intent(msg).with_capture())
            }
            PointerPhase::Move => self.curve_drag.as_ref()
                .map(|d| Update::intent(d.contact_msg(ContactPhase::Move, d.local(event.pos)))),
            PointerPhase::Up | PointerPhase::Cancel => self.curve_drag.take().map(|d| {
                let ph = if event.phase == PointerPhase::Cancel { ContactPhase::Cancel } else { ContactPhase::Up };
                Update::intent(d.contact_msg(ph, d.local(event.pos))).with_release()
            }),
            PointerPhase::Leave => None,
        }
    }
}

fn prop_row_h(kind: &PropertyKind, std_h: f32, curve_h: f32, grad_h: f32) -> f32 {
    match kind {
        PropertyKind::Number { .. } => NUMBER_MEASURE_HEIGHT,
        PropertyKind::Curve => curve_h, PropertyKind::Gradient => grad_h, _ => std_h,
    }
}

impl PanelModule for PropertiesPanel {
    fn panel(&self) -> Panel { Panel::Properties }
    fn deps(&self) -> PanelDeps { PanelDeps::DOCUMENT_PROPERTIES }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let m = ctx.metrics;
        let std_h = m.control_height + m.spacing.md;
        let rows_h: f32 = ctx.snapshot.document.layer_properties.controls.iter()
            .map(|c| prop_row_h(&c.kind, std_h, CURVE_MEASURE_HEIGHT, GRADIENT_MEASURE_HEIGHT))
            .sum();
        let h = m.spacing.panel_inset * 2.0 + MEASURE_TITLE_HEIGHT
            + m.control_height + m.spacing.lg + rows_h;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let m = ctx.theme.metrics;
        let pad = m.spacing.panel_inset;
        let viewport = Rect::new(
            body.x + pad, body.y + pad,
            (body.width - pad * 2.0).max(MIN_VIEWPORT_SIZE),
            (body.height - pad * 2.0).max(MIN_VIEWPORT_SIZE),
        );
        let inner_w = viewport.width;
        let snapshot = ctx.snapshot;
        let props = &snapshot.document.layer_properties;
        let row_step = m.control_height + m.spacing.md;
        let controls_h: f32 = props.controls.iter().map(|c| {
            let sec = if c.section.is_some() { SECTION_HEIGHT } else { 0.0 };
            sec + prop_row_h(&c.kind, row_step, CURVE_ROW_HEIGHT, GRADIENT_ROW_HEIGHT)
        }).sum();
        let has_type_row = !props.layer_type.is_empty() || props.add_filter.is_some();
        let has_action_row = props.pages.len() > 1 || !props.actions.is_empty();
        let header_h = TITLE_ROW_HEIGHT
            + row_step * (usize::from(has_type_row) + usize::from(has_action_row)) as f32;
        let content_h = (header_h + controls_h + CONTENT_BOTTOM_PAD).max(viewport.height);

        ctx.with_scroll(viewport, content_h, |ctx, _| {
            let mut y = viewport.y;
            let label_h = m.typography.label.line_height;
            let full = |y: f32, h: f32| Rect::new(viewport.x, y, inner_w, h);
            let label_row = |ctx: &mut PanelContentContext<'_>, y: f32, w: f32, text: &str| {
                let r = Rect::new(viewport.x, y + m.spacing.md, w, label_h);
                ctx.text(r, text, TextRole::Body, TextAlign::Start);
            };
            let fb = snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_PROPERTIES);
            let title = if !props.title.is_empty() { props.title.as_str() }
                else if !props.name.is_empty() { props.name.as_str() }
                else { fb.as_ref() };
            ctx.text(full(y, m.typography.title.line_height), title, TextRole::Title, TextAlign::Start);
            y += TITLE_ROW_HEIGHT;

            if has_type_row {
                let btn_w = if props.add_filter.is_some() {
                    (inner_w * ADD_FILTER_WIDTH_RATIO).clamp(ADD_FILTER_MIN_WIDTH, ADD_FILTER_MAX_WIDTH)
                } else { 0.0 };
                if !props.layer_type.is_empty() {
                    let type_r = Rect::new(
                        viewport.x, y + m.spacing.pad_compact,
                        (inner_w - btn_w - m.spacing.md).max(LAYER_TYPE_MIN_WIDTH),
                        m.typography.header.line_height,
                    );
                    ctx.text(type_r, &props.layer_type, TextRole::CaptionSecondary, TextAlign::Start);
                }
                if let Some(menu) = &props.add_filter {
                    let btn_r = Rect::new(viewport.max_x() - btn_w, y, btn_w, m.control_height);
                    ctx.menu_button(btn_r, Some("layer-add-filter-symbolic"), menu.title.as_str(), None);
                }
                y += row_step;
            }

            if has_action_row {
                let mut x = viewport.x;
                if props.pages.len() > 1 {
                    let label = props.page.as_deref()
                        .and_then(|id| props.pages.iter().find(|p| p.id == id))
                        .or_else(|| props.pages.first())
                        .map_or("", |p| p.label.as_str());
                    let pw = (inner_w * PAGE_MENU_WIDTH_RATIO)
                        .clamp(PAGE_MENU_MIN_WIDTH, PAGE_MENU_MAX_WIDTH);
                    ctx.menu_button(Rect::new(x, y, pw, m.control_height), None, label, None);
                    x += pw + m.spacing.sm;
                }
                for (act_idx, act) in props.actions.iter().enumerate() {
                    let aw = (act.label.len() as f32 * ACTION_BTN_CHAR_WIDTH + ACTION_BTN_PAD_X)
                        .clamp(ACTION_BTN_MIN_WIDTH, ACTION_BTN_MAX_WIDTH);
                    if x + aw > viewport.max_x() { break; }
                    let ar = Rect::new(x, y, aw, m.control_height);
                    let action = UiAction::Effect { action: act.action.clone() };
                    let key = hash_key((1u8, act_idx));
                    let state = ctx.interaction_for_action(key, None);
                    ctx.control_button(ar, act.label.as_str(), true, state);
                    ctx.push_action_hit(ar, key, action);
                    x += aw + m.spacing.sm;
                }
                y += row_step;
            }

            let (mut last_section, layer_id, mut curve_seq) = (None, props.layer.unwrap_or(0), 0);
            for (ctrl_idx, control) in props.controls.iter().enumerate() {
                let label = control.label.as_str();
                if let Some(sec) = control.section.as_deref() && last_section != Some(sec) {
                    last_section = Some(sec);
                    let sr = full(y + m.spacing.xs, label_h);
                    ctx.text(sr, sec, TextRole::SectionHeading, TextAlign::Start);
                    y += SECTION_HEIGHT;
                }
                let set_effect = |value| UiAction::Effect {
                    action: EffectAction::Set { layer: layer_id, key: control.key.clone(), value },
                };
                match &control.kind {
                    PropertyKind::Number { numeric } => {
                        let value = match control.value { EffectValue::Number(v) => v, _ => 0.0 };
                        let id = if control.key == "opacity" { SliderId::LayerOpacity(layer_id) }
                            else { SliderId::LayerProperty { layer: layer_id, key: control.key.clone() } };
                        ctx.numeric_slider(id, label, numeric, value, full(y, NUMBER_ROW_HEIGHT));
                        y += NUMBER_ROW_HEIGHT + m.spacing.sm;
                    }
                    PropertyKind::Toggle => {
                        let on = matches!(control.value, EffectValue::Toggle(true));
                        let lw = (inner_w - TOGGLE_TRAIL_RESERVE).max(TOGGLE_LABEL_MIN_WIDTH);
                        label_row(ctx, y, lw, label);
                        let sw_r = Rect::new(
                            viewport.max_x() - m.prop_toggle_width,
                            y + (m.control_height - m.prop_toggle_height) * 0.5,
                            m.prop_toggle_width, m.prop_toggle_height,
                        );
                        let key = hash_key((2u8, ctrl_idx, control.key.as_str()));
                        let action = (!control.disabled && layer_id != 0)
                            .then(|| set_effect(EffectValue::Toggle(!on)));
                        let state = if action.is_some() {
                            ctx.interaction_for_action(key, None)
                        } else { Interaction::NONE }
                            .with(Interaction::DISABLED, control.disabled);
                        ToggleSwitch { class: CapyClass, rect: sw_r, on, state }
                            .paint(&mut ctx.paint, ctx.theme);
                        ctx.record(ElementKind::Toggle, sw_r, None);
                        if let Some(a) = action { ctx.push_action_hit(sw_r, key, a); }
                        y += row_step;
                    }
                    PropertyKind::Choice { options } => {
                        let idx = match control.value { EffectValue::Choice(i) => i as usize, _ => 0 };
                        let chosen =
                            options.get(idx).or_else(|| options.first()).map_or("", |s| s.as_ref());
                        let lw = (inner_w * CHOICE_LABEL_RATIO)
                            .clamp(CHOICE_LABEL_MIN_WIDTH, CHOICE_LABEL_MAX_WIDTH);
                        label_row(ctx, y, lw, label);
                        let dd_r = Rect::new(
                            viewport.x + lw + m.spacing.sm, y,
                            (inner_w - lw - m.spacing.sm).max(CHOICE_MENU_MIN_WIDTH), m.control_height,
                        );
                        let next_idx = if options.is_empty() { 0 } else { (idx + 1) % options.len() };
                        let key = hash_key((3u8, ctrl_idx, control.key.as_str()));
                        let action = (!control.disabled && layer_id != 0 && options.len() > 1).then(|| {
                            let act = if control.key == "blend" {
                                let blend = LayerBlend::ALL.get(next_idx).copied()
                                    .unwrap_or(LayerBlend::Normal);
                                let action = LayerAction::Blend { id: layer_id, value: blend.code() };
                                UiAction::Layer { action }
                            } else {
                                set_effect(EffectValue::Choice(next_idx as u32))
                            };
                            (key, act)
                        });
                        ctx.menu_button(dd_r, None, chosen, action);
                        y += row_step;
                    }
                    PropertyKind::Color { .. } => {
                        let lw = (inner_w - COLOR_TRAIL_RESERVE).max(COLOR_LABEL_MIN_WIDTH);
                        label_row(ctx, y, lw, label);
                        let sw_r = Rect::new(
                            viewport.max_x() - SWATCH_WIDTH, y + m.spacing.xs,
                            SWATCH_WIDTH, m.control_height - m.spacing.sm,
                        );
                        let color = match control.value {
                            EffectValue::Color(c) => Some(srgb_from_rgb_color(c)), _ => None,
                        };
                        paint_property_color_swatch(&mut ctx.paint, ctx.theme, sw_r, color);
                        ctx.record(ElementKind::Button, sw_r, None);
                        y += row_step;
                    }
                    PropertyKind::Curve => {
                        let plot_r = full(y, CURVE_PLOT_HEIGHT);
                        paint_curve_plot(&mut ctx.paint, ctx.theme, plot_r, control.plot.as_slice());
                        ctx.record(ElementKind::CustomDrawing, plot_r, None);
                        if !control.disabled && layer_id != 0 {
                            let part = PanelPart::CurvePlot {
                                layer_id, key: control.key.clone(), label: control.label.clone(),
                                epoch: control.curve.as_ref().map_or(0, |c| c.epoch),
                            };
                            if let Some(wr) = ctx.push_part_cursor(plot_r, CursorIcon::Crosshair, part) {
                                ctx.declare(None, NodeId(CURVE_PLOT_BASE + curve_seq), || {
                                    let aid = format!("property-{}-curve", control.key);
                                    focusable_node(Role::Canvas, aid, label, wr)
                                });
                                curve_seq += 1;
                            }
                        }
                        let lr = full(plot_r.max_y() + m.spacing.sm, label_h);
                        ctx.text(lr, label, TextRole::CaptionSecondary, TextAlign::Start);
                        y += CURVE_ROW_HEIGHT;
                    }
                    PropertyKind::Gradient => {
                        let bar_r = full(y, GRADIENT_BAR_HEIGHT);
                        let def_grad = GradientDefinition::default();
                        let grad = match &control.value {
                            EffectValue::Gradient(g) => g, _ => &def_grad,
                        };
                        let sel = control.gradient.as_ref().map(|g| g.selected);
                        ctx.gradient_bar(bar_r, Radii::uniform(m.radius.control), grad, sel);
                        ctx.record(ElementKind::CustomDrawing, bar_r, None);
                        let lr = full(bar_r.max_y() + GRADIENT_LABEL_GAP, label_h);
                        ctx.text(lr, label, TextRole::Caption, TextAlign::Start);
                        y += GRADIENT_ROW_HEIGHT;
                    }
                }
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(r) =
                    handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx)
                {
                    return r;
                }
                if let Some(r) = self.curve_pointer(event, part, hit_rect) { return r; }
                handle_scrollbar_pointer(&mut self.scroll, event, part)
                    .unwrap_or_else(|| handle_scroll_view_pointer(&mut self.scroll, event, part, ctx))
            }
            PanelEvent::Cancel => {
                let mut resp = dispatch_standard_panel_event(
                    Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Cancel,
                );
                if let Some(d) = self.curve_drag.take() {
                    let msg = d.contact_msg(ContactPhase::Cancel, [0.0, 0.0]);
                    resp.merge(Update::intent(msg).with_release());
                }
                resp
            }
            other => {
                dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), other)
            }
        }
    }
}
