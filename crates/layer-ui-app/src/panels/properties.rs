use accesskit::{NodeId, Role};
use ctk::a11y::focusable_node;
use ctk::{
    PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, SliderGroup, ToggleSwitch, Update,
    hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign};
use layer_core::{EffectValue, GradientDefinition, LayerBlend};
use layer_ui::{
    ContactPhase, CurveEditorAction, CurveEditorTarget, CustomizationAction, EffectAction,
    GradientEdit, LayerAction, MessageId, Panel, PanelScrollMeasurement, PropertyKind, UiAction,
};
use layer_ui_kit::CapyClass;
use layer_ui_kit::components::charts::{
    CurvePlotSpec, HdrSwatchTileSpec, hdr_headroom, paint_curve_plot, paint_hdr_swatch_tile,
    properties_content_height, properties_gradient_stop_rect, properties_swatch_rect,
    properties_toggle_rect,
};
use layer_ui_kit::components::controls::TextRole;
use layer_ui_kit::metrics::properties::*;

use crate::SliderId;
use crate::a11y::CURVE_PLOT_BASE;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, handle_scroll_view_pointer, handle_scrollbar_pointer,
    handle_slider_group_pointer, linear_srgb_from_rgb_color,
};

struct CurveDrag { layer_id: u64, key: String, epoch: u64, rect: Rect }

impl CurveDrag {
    fn contact_msg(&self, phase: ContactPhase, point: [f32; 2]) -> AppIntent {
        AppIntent::Ui(UiAction::CurveEditor {
            target: CurveEditorTarget::Effect { layer: self.layer_id, key: self.key.clone() },
            action: CurveEditorAction::Contact { epoch: self.epoch, phase, point, extent: [self.rect.width.max(1.0), self.rect.height.max(1.0)] },
        })
    }
    fn local(&self, pos: [f32; 2]) -> [f32; 2] { [pos[0] - self.rect.x, pos[1] - self.rect.y] }
}

pub struct PropertiesPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
    curve_drag: Option<CurveDrag>,
}

impl PropertiesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        let sliders = SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_) | SliderId::LayerProperty { .. }));
        Self { sliders, scroll: ScrollView::new(scroll_key), curve_drag: None }
    }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.curve_drag.is_some() }

    fn curve_pointer(&mut self, event: &PointerEvent, part: Option<&PanelPart>, rect: Rect) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::CurvePlot { layer_id, key, epoch, .. }) = part else { return None };
                let d = CurveDrag { layer_id: *layer_id, key: key.clone(), epoch: *epoch, rect };
                let msg = d.contact_msg(ContactPhase::Down, d.local(event.pos));
                self.curve_drag = Some(d);
                Some(Update::intent(msg).with_capture())
            }
            PointerPhase::Move => self.curve_drag.as_ref().map(|d| Update::intent(d.contact_msg(ContactPhase::Move, d.local(event.pos)))),
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => self.curve_drag.take().map(|d| {
                let ph = if event.phase == PointerPhase::Up { ContactPhase::Up } else { ContactPhase::Cancel };
                Update::intent(d.contact_msg(ph, d.local(event.pos))).with_release()
            }),
        }
    }
}

impl PanelModule for PropertiesPanel {
    fn panel(&self) -> Panel { Panel::Properties }
    fn deps(&self) -> PanelDeps { PanelDeps::DOCUMENT_PROPERTIES.union(PanelDeps::HDR) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        let h = ctx.metrics.spacing.panel_inset * 2.0 + properties_content_height(&ctx.snapshot.document.layer_properties, ctx.metrics);
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let pad = m.spacing.panel_inset;
        let viewport = Rect::new(body.x + pad, body.y + pad, (body.width - pad * 2.0).max(MIN_VIEWPORT_SIZE), (body.height - pad * 2.0).max(MIN_VIEWPORT_SIZE));
        let (inner_w, props, row_step) = (viewport.width, &snapshot.document.layer_properties, m.control_height + m.spacing.md);
        let has_type_row = !props.layer_type.is_empty() || props.add_filter.is_some();
        let has_action_row = props.pages.len() > 1 || !props.actions.is_empty();
        let content_h = properties_content_height(props, &m).max(viewport.height);
        let headroom = hdr_headroom(snapshot.is_float_document, snapshot.preview_sdr, snapshot.display_headroom);
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);

        ctx.with_scroll(viewport, content_h, |ctx, _| {
            let (mut y, label_h) = (viewport.y, m.typography.label.line_height);
            let full = |y: f32, h: f32| Rect::new(viewport.x, y, inner_w, h);
            let label_row = |ctx: &mut PanelContentContext<'_>, y: f32, w: f32, text: &str| {
                ctx.text(Rect::new(viewport.x, y + m.spacing.md, w, label_h), text, TextRole::Body, TextAlign::Start);
            };
            let fb = snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_PROPERTIES);
            let title = if !props.title.is_empty() { props.title.as_str() } else if !props.name.is_empty() { props.name.as_str() } else { fb.as_ref() };
            ctx.text(full(y, m.typography.title.line_height), title, TextRole::Title, TextAlign::Start);
            y += TITLE_ROW_HEIGHT;

            let layer_id = props.layer.unwrap_or(0);
            if has_type_row {
                let btn_w = if props.add_filter.is_some() { (inner_w * ADD_FILTER_WIDTH_RATIO).clamp(ADD_FILTER_MIN_WIDTH, ADD_FILTER_MAX_WIDTH) } else { 0.0 };
                if !props.layer_type.is_empty() {
                    ctx.text(Rect::new(viewport.x, y + m.spacing.pad_compact, (inner_w - btn_w - m.spacing.md).max(LAYER_TYPE_MIN_WIDTH), m.typography.header.line_height), &props.layer_type, TextRole::CaptionSecondary, TextAlign::Start);
                }
                if let Some(menu) = &props.add_filter {
                    let act = props.enabled.then(|| (hash_key((10u8, layer_id)), UiAction::Customize { action: CustomizationAction::SetPanelVisible { panel: Panel::Adjustments, visible: true } }));
                    ctx.menu_button(Rect::new(viewport.max_x() - btn_w, y, btn_w, m.control_height), Some("layer-add-filter-symbolic"), menu.title.as_str(), act);
                }
                y += row_step;
            }

            if has_action_row {
                let mut x = viewport.x;
                if props.pages.len() > 1 {
                    let cur = props.page.as_deref().and_then(|id| props.pages.iter().position(|p| p.id == id)).unwrap_or(0);
                    let next = (cur + 1) % props.pages.len();
                    let label = props.pages.get(cur).map_or("", |p| p.label.as_str());
                    let pw = (inner_w * PAGE_MENU_WIDTH_RATIO).clamp(PAGE_MENU_MIN_WIDTH, PAGE_MENU_MAX_WIDTH);
                    let act = (props.enabled && layer_id != 0).then(|| (hash_key((11u8, layer_id)), UiAction::Effect { action: EffectAction::SelectPage { layer: layer_id, page: props.pages[next].id.clone() } }));
                    ctx.menu_button(Rect::new(x, y, pw, m.control_height), None, label, act);
                    x += pw + m.spacing.sm;
                }
                for (ai, act) in props.actions.iter().enumerate() {
                    let aw = (act.label.len() as f32 * ACTION_BTN_CHAR_WIDTH + ACTION_BTN_PAD_X).clamp(ACTION_BTN_MIN_WIDTH, ACTION_BTN_MAX_WIDTH);
                    if x + aw > viewport.max_x() { break; }
                    let (ar, key) = (Rect::new(x, y, aw, m.control_height), hash_key((1u8, ai)));
                    let st = ctx.action_state(key, props.enabled);
                    ctx.control_button(ar, act.label.as_str(), true, st);
                    if props.enabled { ctx.push_action_hit(ar, key, UiAction::Effect { action: act.action.clone() }); }
                    x += aw + m.spacing.sm;
                }
                y += row_step;
            }

            let (mut last_section, mut curve_seq) = (None, 0);
            for (ci, control) in props.controls.iter().enumerate() {
                let (row_enabled, label) = (props.enabled && !control.disabled && layer_id != 0, control.label.as_str());
                if let Some(sec) = control.section.as_deref() && last_section != Some(sec) {
                    last_section = Some(sec);
                    ctx.text(full(y + m.spacing.xs, label_h), sec, TextRole::SectionHeading, TextAlign::Start);
                    y += SECTION_HEIGHT;
                }
                let set_effect = |value| UiAction::Effect { action: EffectAction::Set { layer: layer_id, key: control.key.clone(), value } };
                match &control.kind {
                    PropertyKind::Number { numeric } => {
                        let value = match control.value { EffectValue::Number(v) => v, _ => 0.0 };
                        let id = if control.key == "opacity" { SliderId::LayerOpacity(layer_id) } else { SliderId::LayerProperty { layer: layer_id, key: control.key.clone() } };
                        ctx.numeric_slider(id, label, numeric, value, full(y, NUMBER_ROW_HEIGHT));
                        y += NUMBER_ROW_HEIGHT + m.spacing.sm;
                    }
                    PropertyKind::Toggle => {
                        let on = matches!(control.value, EffectValue::Toggle(true));
                        label_row(ctx, y, (inner_w - TOGGLE_TRAIL_RESERVE).max(TOGGLE_LABEL_MIN_WIDTH), label);
                        let (sw_r, key) = (properties_toggle_rect(viewport.max_x(), y, &m), hash_key((2u8, ci, control.key.as_str())));
                        ToggleSwitch { class: CapyClass, rect: sw_r, on, state: ctx.action_state(key, row_enabled) }.paint(&mut ctx.paint, ctx.theme);
                        ctx.record(ElementKind::Toggle, sw_r, None);
                        if row_enabled { ctx.push_action_hit(sw_r, key, set_effect(EffectValue::Toggle(!on))); }
                        y += row_step;
                    }
                    PropertyKind::Choice { options } => {
                        let idx = match control.value { EffectValue::Choice(i) => i as usize, _ => 0 };
                        let chosen = options.get(idx).or_else(|| options.first()).map_or("", |s| s.as_ref());
                        let lw = (inner_w * CHOICE_LABEL_RATIO).clamp(CHOICE_LABEL_MIN_WIDTH, CHOICE_LABEL_MAX_WIDTH);
                        label_row(ctx, y, lw, label);
                        let dd_r = Rect::new(viewport.x + lw + m.spacing.sm, y, (inner_w - lw - m.spacing.sm).max(CHOICE_MENU_MIN_WIDTH), m.control_height);
                        let next_idx = if options.is_empty() { 0 } else { (idx + 1) % options.len() };
                        let key = hash_key((3u8, ci, control.key.as_str()));
                        let act = (row_enabled && options.len() > 1).then(|| {
                            let a = if control.key == "blend" {
                                UiAction::Layer { action: LayerAction::Blend { id: layer_id, value: LayerBlend::ALL.get(next_idx).copied().unwrap_or(LayerBlend::Normal).code() } }
                            } else { set_effect(EffectValue::Choice(next_idx as u32)) };
                            (key, a)
                        });
                        ctx.menu_button(dd_r, None, chosen, act);
                        y += row_step;
                    }
                    PropertyKind::Color { .. } => {
                        label_row(ctx, y, (inner_w - COLOR_TRAIL_RESERVE).max(COLOR_LABEL_MIN_WIDTH), label);
                        let (sw_r, key) = (properties_swatch_rect(viewport.max_x(), y, &m), hash_key((4u8, ci, control.key.as_str())));
                        let lin = match control.value { EffectValue::Color(c) => Some(linear_srgb_from_rgb_color(c)), _ => None };
                        let spec = HdrSwatchTileSpec::tile(sw_r, lin, headroom, rendition, false, false, ctx.action_state(key, row_enabled));
                        paint_hdr_swatch_tile(&mut ctx.paint, ctx.theme, &spec);
                        ctx.record(ElementKind::Button, sw_r, None);
                        if row_enabled {
                            let act = control.color_action.clone().unwrap_or_else(|| UiAction::Effect { action: EffectAction::UseCurrentColor { layer: layer_id, key: control.key.clone() } });
                            ctx.push_action_hit(sw_r, key, act);
                        }
                        y += row_step;
                    }
                    PropertyKind::Curve => {
                        let plot_r = full(y, CURVE_PLOT_HEIGHT);
                        let pts: &[[f32; 2]] = match &control.value { EffectValue::Curve(p) => p.as_slice(), _ => &[] };
                        paint_curve_plot(&mut ctx.paint, ctx.theme, &CurvePlotSpec {
                            rect: plot_r, points: pts, plot: control.plot.as_slice(),
                            selected: control.curve.as_ref().and_then(|c| c.selected),
                            control_polygon: control.curve.as_ref().is_some_and(|c| c.control_polygon),
                            curve_white: props.curve_white, disabled: !row_enabled,
                        });
                        ctx.record(ElementKind::CustomDrawing, plot_r, None);
                        if row_enabled {
                            let part = PanelPart::CurvePlot { layer_id, key: control.key.clone(), label: control.label.clone(), epoch: control.curve.as_ref().map_or(0, |c| c.epoch) };
                            if let Some(wr) = ctx.push_part_cursor(plot_r, CursorIcon::Crosshair, part) {
                                ctx.declare(None, NodeId(CURVE_PLOT_BASE + curve_seq), || focusable_node(Role::Canvas, format!("property-{}-curve", control.key), label, wr));
                                curve_seq += 1;
                            }
                        }
                        ctx.text(full(plot_r.max_y() + m.spacing.sm, label_h), label, TextRole::CaptionSecondary, TextAlign::Start);
                        y += CURVE_ROW_HEIGHT;
                    }
                    PropertyKind::Gradient => {
                        let (bar_r, def_grad) = (full(y, GRADIENT_BAR_HEIGHT), GradientDefinition::default());
                        let grad = match &control.value { EffectValue::Gradient(g) => g, _ => &def_grad };
                        ctx.gradient_bar(bar_r, Radii::uniform(m.radius.control), grad, control.gradient.as_ref().map(|g| g.selected));
                        ctx.record(ElementKind::CustomDrawing, bar_r, None);
                        if row_enabled && let Some(gc) = control.gradient.as_ref() {
                            for (si, stop) in grad.stops.iter().enumerate() {
                                let sr = properties_gradient_stop_rect(bar_r, stop.position, &m);
                                let act = UiAction::Effect { action: EffectAction::Gradient { target: gc.destination.clone(), edit: GradientEdit::Stop { index: Some(si), position: stop.position, color: None, remove: false } } };
                                ctx.push_action_hit(sr, hash_key((5u8, ci, si)), act);
                            }
                        }
                        ctx.text(full(bar_r.max_y() + GRADIENT_LABEL_GAP, label_h), label, TextRole::Caption, TextAlign::Start);
                        y += GRADIENT_ROW_HEIGHT;
                    }
                }
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(r) = handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx) { return r; }
                if let Some(r) = self.curve_pointer(event, part, hit_rect) { return r; }
                handle_scrollbar_pointer(&mut self.scroll, event, part)
                    .unwrap_or_else(|| handle_scroll_view_pointer(&mut self.scroll, event, part, ctx))
            }
            PanelEvent::Cancel => {
                let mut resp = dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Cancel);
                if let Some(d) = self.curve_drag.take() { resp.merge(Update::intent(d.contact_msg(ContactPhase::Cancel, [0.0, 0.0])).with_release()); }
                resp
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), other),
        }
    }
}

#[cfg(test)]
mod tests {
    use ctk::{MouseButton, PointerEvent, PointerPhase, ScrollAreaKey, UpdateOp};
    use super::*;

    #[test]
    fn pointer_leave_cancels_active_curve_drag_instead_of_wedging() {
        let mut panel = PropertiesPanel::new(ScrollAreaKey(3));
        let plot_r = Rect::new(10.0, 20.0, 120.0, 124.0);
        let part = PanelPart::CurvePlot { layer_id: 9, key: "rgb".into(), label: "RGB".into(), epoch: 4 };
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [40.0, 60.0], [400.0, 400.0], 0);
        let u1 = panel.curve_pointer(&down, Some(&part), plot_r).expect("down captured");
        assert!(panel.has_extra_interaction() && u1.ops.iter().any(|op| matches!(op, UpdateOp::Intent(_))));

        let leave = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Leave, [40.0, 60.0], [400.0, 400.0], 10);
        let u2 = panel.curve_pointer(&leave, None, plot_r).expect("leave cancels drag");
        assert!(!panel.has_extra_interaction());
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Ui(UiAction::CurveEditor { action: CurveEditorAction::Contact { phase: ContactPhase::Cancel, .. }, .. })))));
    }
}
