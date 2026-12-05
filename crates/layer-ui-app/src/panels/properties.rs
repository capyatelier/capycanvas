use accesskit::{NodeId, Role};
use ctk::a11y::focusable_node;
use ctk::{
    ImeCursorState, PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, SliderGroup, Update,
    hash_key,
};
use ctk_scene::{CursorIcon, Rect, TextAlign};
use layer_core::EffectValue;
use layer_ui::{
    ContactPhase, ContextMenu, CurveEditorAction, CurveEditorTarget, EffectAction,
    MessageId, Panel, PropertyHeaderPart, PropertyKind, PropertyColorTarget, UiAction,
};
use layer_ui_kit::components::charts::{
    CurvePlotSpec, HdrSwatchTileSpec, hdr_headroom, paint_curve_plot, paint_hdr_swatch_tile,
    visit_property_controls, PropertyPanelLayout, PropertyControlRects, paint_property_toggle,
};
use layer_ui_kit::components::controls::TextRole;

use crate::SliderId;
use crate::a11y::CURVE_PLOT_BASE;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, NumericPanelControls, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    linear_srgb_from_rgb_color, menu_choice, paint_context_menu_button, bind_panel_button, PanelButtonOptions, PanelIcon, paint_panel_icon_button,
};

pub(crate) fn measure_properties(ctx: &PanelMeasureContext<'_>) -> f32 {
    let props = &ctx.snapshot.document.layer_properties;
    PropertyPanelLayout::measured_height(props, ctx.inner_width, ctx.metrics)
}

struct CurveDrag { layer_id: u64, key: String, epoch: u64, rect: Rect }

impl CurveDrag {
    fn contact_msg(&self, phase: ContactPhase, point: [f32; 2]) -> AppIntent {
        AppIntent::from(UiAction::CurveEditor {
            target: CurveEditorTarget::Effect { layer: self.layer_id, key: self.key.clone() },
            action: CurveEditorAction::Contact { epoch: self.epoch, phase, point, extent: [self.rect.width.max(1.0), self.rect.height.max(1.0)] },
        })
    }
    fn local(&self, pos: [f32; 2]) -> [f32; 2] { [pos[0] - self.rect.x, pos[1] - self.rect.y] }
}

pub struct PropertiesPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView,
    curve_drag: Option<CurveDrag>,
    gradient: super::gradient::GradientEditor,
    numbers: NumericPanelControls,
}

impl PropertiesPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        let sliders = SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_) | SliderId::LayerProperty { .. } | SliderId::GradientPosition { target: layer_ui::GradientDestination::Effect { .. }, .. }));
        Self { sliders, scroll: ScrollView::new(scroll_key), curve_drag: None, gradient: Default::default(), numbers: NumericPanelControls::new(Panel::Properties) }
    }

    fn curve_pointer(curve_drag: &mut Option<CurveDrag>, event: &PointerEvent, part: Option<&PanelPart>, rect: Rect) -> Option<Update<AppIntent>> {
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::CurvePlot { layer_id, key, epoch, .. }) = part else { return None };
                let d = CurveDrag { layer_id: *layer_id, key: key.clone(), epoch: *epoch, rect };
                let msg = d.contact_msg(ContactPhase::Down, d.local(event.pos));
                *curve_drag = Some(d);
                Some(Update::intent(msg).with_capture())
            }
            PointerPhase::Move => curve_drag.as_ref().map(|d| Update::intent(d.contact_msg(ContactPhase::Move, d.local(event.pos)))),
            PointerPhase::Up | PointerPhase::Cancel | PointerPhase::Leave => curve_drag.take().map(|d| {
                let ph = if event.phase == PointerPhase::Up { ContactPhase::Up } else { ContactPhase::Cancel };
                Update::intent(d.contact_msg(ph, d.local(event.pos))).with_release()
            }),
        }
    }
}

impl PanelModule for PropertiesPanel {
    fn extra_revision(&self) -> u64 { self.numbers.revision }
    fn has_extra_interaction(&self) -> bool { self.curve_drag.is_some() || self.gradient.dragging() || self.numbers.state.has_active_drag() }
    fn held_key(&self, node: accesskit::NodeId) -> Option<&ctk::HeldKey> { self.gradient.held_key(node) }
    fn active_editor(&self, node: accesskit::NodeId) -> Option<&ctk::InlineTextEditor> { self.numbers.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.numbers.state.ime_state() }



    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        self.numbers.scope(ctx);
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let Some(viewport) = PropertyPanelLayout::viewport(body, &m) else { return; };
        let props = &snapshot.document.layer_properties;
        let layout = PropertyPanelLayout::compute(viewport, props, &m);
        let headroom = hdr_headroom(snapshot.is_float_document, snapshot.preview_sdr, snapshot.display_headroom);
        let rendition = ctx.optimistic_sdr.unwrap_or(snapshot.sdr_rendition);

        ctx.with_scroll(layout.viewport, layout.content_height, |ctx, _| {
            let fb = snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_PROPERTIES);
            let title = if !props.title.is_empty() { props.title.as_str() } else if !props.name.is_empty() { props.name.as_str() } else { fb.as_ref() };
            ctx.text(layout.title, title, TextRole::Title, TextAlign::Start);
            let layer_id = props.layer.unwrap_or(0);
            if let Some(rect) = layout.layer_type {
                ctx.text(rect, &props.layer_type, TextRole::CaptionSecondary, TextAlign::Start);
            }
            if let (Some(rect), Some(menu)) = (layout.add_filter, &props.add_filter) {
                paint_context_menu_button(ctx, rect, Some("layer-add-filter-symbolic"), menu.title.as_str(), hash_key(("add-filter", layer_id)), props.enabled.then(|| menu.clone()));
            }

            for (action, rect) in layout.actions {
                if let Some((label, model)) = props.header_menu(action) {
                    let key = match action {
                        PropertyHeaderPart::Pages => hash_key(("property-page", layer_id)),
                        PropertyHeaderPart::Resource => hash_key(("property-resource", layer_id)),
                        PropertyHeaderPart::Group { id, .. } => hash_key(("property-group", layer_id, id)),
                        PropertyHeaderPart::Command { .. } => unreachable!(),
                    };
                    paint_context_menu_button(ctx, rect, None, label, key, model);
                } else if let PropertyHeaderPart::Command { index: idx, .. } = action {
                    let a = &props.actions[idx];
                    let key = hash_key(("property-action", layer_id, idx));
                    let st = ctx.action_state(key, props.enabled);
                    ctx.control_button(rect, &a.label, true, st);
                    bind_panel_button(ctx, rect, key, UiAction::Effect { action: a.action.clone() }, &a.label, PanelButtonOptions { enabled: props.enabled, ..Default::default() });
                }
            }

            let mut curve_seq = 0;
            visit_property_controls(props, &m, layout.controls, |_, control, row, section| {
                let rects = PropertyControlRects::compute(row, control, &m);
                let (row_enabled, label) = (props.enabled && !control.disabled && props.layer.is_some(), control.label.as_str());
                if let Some((sec, rect)) = section {
                    ctx.text(rect, sec, TextRole::SectionHeading, TextAlign::Start);
                }
                let set_effect = |value| UiAction::Effect { action: EffectAction::Set { layer: layer_id, key: control.key.clone(), value } };
                if matches!(control.kind, PropertyKind::Toggle | PropertyKind::Choice { .. } | PropertyKind::Color { .. }) {
                    ctx.text(rects.label, label, TextRole::Body, TextAlign::Start);
                }
                match &control.kind {
                    PropertyKind::Number { numeric } => {
                        let value = match control.value { EffectValue::Number(v) => v, _ => 0.0 };
                        let id = if control.key == "opacity" { SliderId::LayerOpacity(layer_id) } else { SliderId::LayerProperty { layer: layer_id, key: control.key.clone() } };
                        ctx.numeric_slider(id, Some(label), numeric, value, rects.primary, row_enabled);
                    }
                    PropertyKind::Toggle => {
                        let on = matches!(control.value, EffectValue::Toggle(true));
                        let (sw_r, key) = (rects.primary, hash_key(("property-toggle", layer_id, control.key.as_str())));
                        let state = ctx.action_state(key, row_enabled);
                        paint_property_toggle(&mut ctx.paint, ctx.theme, sw_r, on, state);
                        ctx.record(ElementKind::Toggle, sw_r, None);
                        let author = ctx.declares_a11y().then(|| format!("property-{}", control.key));
                        bind_panel_button(ctx, sw_r, key, set_effect(EffectValue::Toggle(!on)), label, PanelButtonOptions {
                            author_id: author.as_deref(), role: Role::Switch, toggled: Some(on), enabled: row_enabled, ..Default::default()
                        });
                    }
                    PropertyKind::Choice { options } => {
                        let idx = match control.value { EffectValue::Choice(i) => i as usize, _ => 0 };
                        let chosen = options.get(idx).or_else(|| options.first()).map_or("", |s| s.as_ref());
                        let key = hash_key(("property-choice", layer_id, control.key.as_str()));
                        let model = (row_enabled && !options.is_empty()).then(|| ContextMenu {
                            title: control.label.to_string(),
                            sections: vec![options.iter().enumerate().map(|(i, label)| menu_choice(label.to_string(), set_effect(EffectValue::Choice(i as u32)), i == idx)).collect()],
                        });
                        paint_context_menu_button(ctx, rects.primary, None, chosen, key, model);
                    }
                    PropertyKind::Color { .. } => {
                        let lin = match control.value { EffectValue::Color(c) => Some(linear_srgb_from_rgb_color(c)), _ => None };
                        let (swatch, bucket) = (rects.primary, rects.secondary);
                        let swatch_key = hash_key(("property-color-edit", layer_id, control.key.as_str()));
                        let enabled = row_enabled && lin.is_some();
                        let spec = HdrSwatchTileSpec::tile(swatch, lin, headroom, rendition, false, false, ctx.action_state(swatch_key, enabled));
                        paint_hdr_swatch_tile(&mut ctx.paint, ctx.theme, &spec);
                        ctx.record(ElementKind::Button, swatch, Some(control.label.as_str()));
                        let target = PropertyColorTarget {
                            document_epoch: snapshot.document.document_file.epoch, property_epoch: props.epoch,
                            layer: layer_id, key: control.key.clone(),
                        };
                        bind_panel_button(ctx, swatch, swatch_key, UiAction::PropertyColorMenu { target }, label, PanelButtonOptions { enabled, ..Default::default() });
                        if let (Some(br), Some(action)) = (bucket, &control.color_action) {
                            let key = hash_key(("property-color-bucket", layer_id, control.key.as_str()));
                            let caption = snapshot.settings.localization.text(MessageId::NATIVE_COLOR_USE_SELECTED);
                            paint_panel_icon_button(ctx, br, key, action.clone(), &caption,
                                PanelButtonOptions { enabled: row_enabled, ..Default::default() }, PanelIcon::Standard("layer-fill-symbolic"));
                        }
                    }
                    PropertyKind::Curve => {
                        let plot_r = rects.primary;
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
                        ctx.text(rects.label, label, TextRole::CaptionSecondary, TextAlign::Start);
                    }
                    PropertyKind::Gradient => {
                        self.gradient.paint(ctx, row, control, &self.numbers, row_enabled);
                    }
                }
            });
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let (gradient, curve_drag) = (&mut self.gradient, &mut self.curve_drag);
        self.numbers.dispatch(&mut self.sliders, Some(&mut self.scroll), event, |_, event| {
            let gradient = gradient.event(event);
            match event {
                PanelEvent::Pointer { event, part, hit_rect, .. } => gradient.or_else(|| Self::curve_pointer(curve_drag, event, *part, *hit_rect)),
                _ => gradient,
            }
        })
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
        let u1 = PropertiesPanel::curve_pointer(&mut panel.curve_drag, &down, Some(&part), plot_r).expect("down captured");
        assert!(panel.has_extra_interaction() && u1.ops.iter().any(|op| matches!(op, UpdateOp::Intent(_))));

        let leave = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Leave, [40.0, 60.0], [400.0, 400.0], 10);
        let u2 = PropertiesPanel::curve_pointer(&mut panel.curve_drag, &leave, None, plot_r).expect("leave cancels drag");
        assert!(!panel.has_extra_interaction());
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui(UiAction::CurveEditor { action: CurveEditorAction::Contact { phase: ContactPhase::Cancel, .. }, .. }))))));
    }
}
