use accesskit::{NodeId, Role};
use ctk::a11y::focusable_node;
use ctk::{
    ImeCursorState, PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, SliderGroup, Update,
    hash_key,
};
use ctk_scene::{CursorIcon, Rect, TextAlign};
use layer_core::EffectValue;
use layer_ui::{
    ContactPhase, ContextMenu, CurveEditorAction, CurveEditorTarget, EffectAction, FontRowView,
    ImportReportAction, MessageId, NumericControl, Panel, PropertyColorTarget, PropertyHeaderPart,
    PropertyKind, UiAction,
};
use layer_ui_kit::components::curve::{CurveEditor, curve_contact, curve_key, curve_remove};
use layer_ui_kit::components::charts::{
    visit_font_notes, visit_property_controls, PropertyPanelLayout, PropertyControlRects, paint_property_histogram,
    paint_property_import_note, paint_property_toggle,
};
use layer_ui_kit::components::controls::{TextRole, ToolNumberStyle};
use layer_ui_kit::metrics::properties::FONT_NOTE_LINES;
use super::tool_settings::BoundNumber;

use crate::SliderId;
use crate::a11y::CURVE_PLOT_BASE;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, NumericPanelControls, PanelEvent, PanelModule, PanelPart,
    menu_choice, paint_context_menu_button, bind_panel_button, PanelButtonOptions, PanelIcon, paint_panel_icon_button,
};

pub(super) fn paint_choice_button(
    ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, (caption, label): (&str, &str),
    action: UiAction, enabled: bool, author: Option<&str>,
) {
    let state = ctx.action_state(key, enabled);
    ctx.with_inventory(|p, t, r| layer_ui_kit::components::controls::paint_panel_menu(p, t, layer_ui_kit::CapyMenuButton::ChoiceField, rect, None, caption, state, r));
    bind_panel_button(ctx, rect, key, action, label, PanelButtonOptions { enabled, has_popup: true, author_id: author, ..Default::default() });
}

pub(super) struct PropertyBinding<'a> {
    pub layer: u64,
    pub epoch: u64,
    pub trial_serial: Option<u64>,
    pub control: &'a layer_ui::PropertyControl,
    pub enabled: bool,
}

impl<'a> PropertyBinding<'a> {
    pub fn number(
        &self,
        numeric: &'a NumericControl,
        label: &'a str,
        style: ToolNumberStyle,
        route_opacity: bool,
    ) -> BoundNumber<'a> {
        let value = match self.control.value { EffectValue::Number(v) => v, _ => 0.0 };
        let id = if route_opacity && self.control.key == "opacity" {
            SliderId::LayerOpacity(self.layer)
        } else {
            SliderId::LayerProperty { layer: self.layer, key: self.control.key.clone() }
        };
        BoundNumber {
            id,
            label,
            tooltip: &self.control.label,
            numeric,
            value,
            style,
            dynamics: None,
            reset: self.control.reset.as_ref(),
            enabled: self.enabled,
        }
    }

    pub fn toggle(&self) -> (bool, UiAction) {
        let on = matches!(self.control.value, EffectValue::Toggle(true));
        let action = UiAction::Effect {
            action: EffectAction::Set {
                layer: self.layer,
                key: self.control.key.clone(),
                value: EffectValue::Toggle(!on),
            },
        };
        (on, action)
    }

    pub fn button(&self) -> Option<(&'a str, UiAction, bool)> {
        match &self.control.kind {
            PropertyKind::Choice { options } => {
                let idx = match self.control.value { EffectValue::Choice(i) => i as usize, _ => 0 };
                let chosen = options.get(idx).or_else(|| options.first()).map_or("", |s| s.as_ref());
                Some((chosen, self.control.picker_action(self.layer)?, true))
            }
            PropertyKind::Action { action } => Some((&self.control.label, (**action).clone(), false)),
            _ => None,
        }
    }

    pub fn paint_button(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, icon: Option<&'static str>, author: Option<&str>) {
        let Some((caption, action, is_picker)) = self.button() else { return };
        if is_picker {
            paint_choice_button(ctx, rect, key, (caption, &self.control.label), action, self.enabled, author);
        } else if let Some(icon) = icon {
            paint_panel_icon_button(ctx, rect, key, action, &self.control.label, PanelButtonOptions { enabled: self.enabled, author_id: author, ..Default::default() }, PanelIcon::Standard(icon));
        } else {
            let state = ctx.action_state(key, self.enabled);
            ctx.control_button(rect, caption, true, state);
            bind_panel_button(ctx, rect, key, action, &self.control.label, PanelButtonOptions { author_id: author, enabled: self.enabled, ..Default::default() });
        }
    }

    pub fn color(&self, ctx: &PanelContentContext<'_>) -> (Option<layer_core::color::RgbColor>, bool, UiAction) {
        let color = match self.control.value { EffectValue::Color(c) => Some(c), _ => None };
        let enabled = self.enabled && color.is_some();
        let target = PropertyColorTarget {
            document_epoch: ctx.snapshot.document.document_file.epoch,
            property_epoch: self.epoch,
            layer: self.layer,
            key: self.control.key.clone(),
            trial_serial: self.trial_serial,
        };
        (color, enabled, UiAction::PropertyColorMenu { target })
    }

    pub fn paint_color(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, key: u64, author: Option<&str>) {
        let (color, enabled, action) = self.color(ctx);
        ctx.color_swatch(rect, color, key, enabled, &self.control.label);
        bind_panel_button(ctx, rect, key, action, &self.control.label, PanelButtonOptions { enabled, author_id: author, ..Default::default() });
    }

    pub fn paint_curve(
        &self,
        ctx: &mut PanelContentContext<'_>,
        rect: Rect,
        white: Option<f32>,
        node: NodeId,
        author: String,
    ) -> bool {
        if let Some(view) = self.control.curve_editor() {
            let histogram = if self.trial_serial.is_none() {
                ctx.snapshot.histograms.tonal_histogram.histogram_plot()
            } else {
                Vec::new()
            };
            CurveEditor { view: &view, white, disabled: !self.enabled, directions: None, histogram: &histogram }
                .paint(&mut ctx.paint, ctx.theme, rect);
        }
        ctx.record(ElementKind::CustomDrawing, rect, Some(&self.control.label));
        if !self.enabled {
            return false;
        }
        let part = PanelPart::CurvePlot {
            layer_id: self.layer,
            key: self.control.key.clone(),
            label: self.control.label.clone(),
            epoch: self.control.curve.as_ref().map_or(self.epoch, |c| c.epoch),
            inset: self.control.curve.as_ref().map_or(0.0, |c| c.inset),
            points: match &self.control.value { EffectValue::Curve(points) => points.len(), _ => 0 },
        };
        if let Some((_, wr)) = ctx.mount_control(rect, part, crate::panel_ctx::MountedFocus::Numeric.control(node, CursorIcon::Default), None) {
            ctx.declare(None, node, || focusable_node(Role::Canvas, author, &self.control.label, wr));
            return true;
        }
        false
    }
}

pub(super) struct CurveDrag {
    press: ctk::PressId,
    layer_id: u64,
    key: String,
    epoch: u64,
    inset: f32,
    rect: Rect,
    points: usize,
    pick_radius: Option<f32>,
    contact: Option<layer_ui::ContactId>,
}

impl CurveDrag {
    fn contact_msg(&self, phase: ContactPhase, pos: [f32; 2]) -> AppIntent {
        let ui = UiAction::CurveEditor {
            target: CurveEditorTarget::Effect { layer: self.layer_id, key: self.key.clone() },
            action: curve_contact(self.rect, self.inset, self.epoch, phase, pos, self.pick_radius),
        };
        super::wrap_contact_tail(self.contact, phase, ui)
    }
}

fn scoped_curve_intent(ctx: &super::PanelEventCtx<'_>, layer: u64, key: &str, action: CurveEditorAction) -> AppIntent {
    super::scope_panel_intent(ctx, UiAction::CurveEditor { target: CurveEditorTarget::Effect { layer, key: key.into() }, action })
}

pub struct PropertiesPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView,
    curve_drag: Option<CurveDrag>,
    curve_points: usize,
    gradient: super::gradient::GradientEditor,
    pub(super) numbers: NumericPanelControls,
}

impl PropertiesPanel {
    pub fn new(scroll_key: ScrollAreaKey, secondary: Option<ctk::MountId>) -> Self {
        let sliders = SliderGroup::with_filter(|id| matches!(id, SliderId::LayerOpacity(_) | SliderId::LayerProperty { .. } | SliderId::GradientPosition { target: layer_ui::GradientDestination::Effect { .. }, .. }));
        Self { sliders, scroll: ScrollView::new(scroll_key), curve_drag: None, curve_points: 0, gradient: Default::default(), numbers: NumericPanelControls::new(Panel::Properties, secondary).with_surface(layer_ui::ControlSurface::LayerProperties) }
    }

    pub(super) fn curve_pointer(
        curve_drag: &mut Option<CurveDrag>,
        last_points: &mut usize,
        event: &PointerEvent,
        part: Option<&PanelPart>,
        rect: Rect,
        ctx: &super::PanelEventCtx<'_>,
    ) -> Option<Update<AppIntent>> {
        let remove_update = |last_points: &mut usize, d: &CurveDrag, fallback, first| {
            let prev_points = *last_points;
            *last_points = d.points;
            let second = event.double_click_second().unwrap_or(event.pos);
            let remove = UiAction::CurveEditor {
                target: CurveEditorTarget::Effect { layer: d.layer_id, key: d.key.clone() },
                action: curve_remove(d.rect, d.inset, d.epoch, second, Some(prev_points), Some(first), d.pick_radius),
            };
            let surface = ctx.control_surface.or_else(|| d.contact.map(|_| layer_ui::ControlSurface::LayerProperties));
            let intent = match surface {
                Some(surface) => {
                    let source = ctx.snapshot.and_then(|s| s.controls.find_action(surface, &remove))
                        .unwrap_or(layer_ui::ControlRef { revision: 0, surface: surface as u32, slot: 0 });
                    AppIntent::from(layer_ui::ControlInput::double_tap(source, remove, fallback))
                }
                None => AppIntent::from(remove),
            };
            Update::intent(intent)
        };
        match event.phase {
            PointerPhase::Down => {
                let Some(PanelPart::CurvePlot { layer_id, key, epoch, inset, points, .. }) = part else { return None };
                if curve_drag.as_ref().is_some_and(|d| event.yields_to(d.press)) { return Some(Update::consumed()); }
                let pick_radius = layer_ui_kit::pointer_kind(event.source).map(layer_ui::curve_pick_radius);
                let mut drag = CurveDrag { press: event.press_or_alloc(), layer_id: *layer_id, key: key.clone(), epoch: *epoch, inset: *inset, rect, points: *points, pick_radius, contact: None };
                if event.is_double_click() && let Some(first) = event.double_click_first() {
                    return Some(remove_update(last_points, &drag, None, first));
                }
                let ui = UiAction::CurveEditor {
                    target: CurveEditorTarget::Effect { layer: *layer_id, key: key.into() },
                    action: curve_contact(rect, *inset, *epoch, ContactPhase::Down, event.pos, pick_radius),
                };
                let (contact, msg) = super::begin_panel_contact(ctx, super::STREAM_CURVE, ui);
                drag.contact = contact;
                *curve_drag = Some(drag);
                Some(Update::intent(msg).with_capture())
            }
            PointerPhase::Move => curve_drag.as_ref().filter(|d| event.belongs_to(d.press)).map(|d| Update::intent(d.contact_msg(ContactPhase::Move, event.pos))),
            PointerPhase::Up => curve_drag.take_if(|d| event.belongs_to(d.press)).map(|d| {
                if event.is_double_click() && let Some(first) = event.double_click_first() {
                    let fallback = d.contact.map(|id| {
                        let up_ui = UiAction::CurveEditor {
                            target: CurveEditorTarget::Effect { layer: d.layer_id, key: d.key.clone() },
                            action: curve_contact(d.rect, d.inset, d.epoch, ContactPhase::Up, event.pos, d.pick_radius),
                        };
                        layer_ui::ControlInput::Up { id, action: Box::new(up_ui) }
                    });
                    return remove_update(last_points, &d, fallback, first).with_release();
                }
                *last_points = d.points;
                Update::intent(d.contact_msg(ContactPhase::Up, event.pos)).with_release()
            }),
            PointerPhase::Cancel | PointerPhase::Leave => curve_drag.take_if(|d| event.belongs_to(d.press))
                .map(|d| Update::intent(d.contact_msg(ContactPhase::Cancel, event.pos)).with_release()),
        }
    }

    pub(super) fn cancel_curve(curve_drag: &mut Option<CurveDrag>) -> Update<AppIntent> {
        curve_drag.take().map_or_else(Update::ignored, |d| {
            Update::intent(d.contact_msg(ContactPhase::Cancel, [d.rect.x, d.rect.y])).with_release()
        })
    }

    pub(super) fn curve_event(
        curve_drag: &mut Option<CurveDrag>,
        last_points: &mut usize,
        event: &PanelEvent<'_, '_>,
    ) -> Option<Update<AppIntent>> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => Self::curve_pointer(curve_drag, last_points, event, *part, *hit_rect, ctx),
            PanelEvent::SecondaryClick { event, part: Some(PanelPart::CurvePlot { layer_id, key, epoch, inset, .. }), hit_rect, ctx } => {
                Some(Update::intent(scoped_curve_intent(
                    ctx,
                    *layer_id,
                    key,
                    curve_remove(*hit_rect, *inset, *epoch, event.pos, None, None, Some(layer_ui::CURVE_PICK_RADIUS_PRECISE)),
                )))
            }
            PanelEvent::Key { key: press, phase: ctk::KeyPhase::Down(_), hit: Some(hit), ctx, .. } => ctx.parts.with_panel(*hit, |_, part| {
                let PanelPart::CurvePlot { layer_id, key, epoch, .. } = part else { return None };
                let [down, up] = curve_key(*epoch, press)?;
                let mut update = Update::intent(scoped_curve_intent(ctx, *layer_id, key, down));
                update.push_intent(scoped_curve_intent(ctx, *layer_id, key, up));
                Some(update)
            }).flatten(),
            _ => None,
        }
    }
}

impl PanelModule for PropertiesPanel {
    fn extra_revision(&self) -> u64 { self.numbers.revision }
    fn has_extra_interaction(&self) -> bool { self.curve_drag.is_some() || self.gradient.dragging() || self.numbers.state.has_active_drag() }
    fn held_key(&self, node: accesskit::NodeId) -> Option<&ctk::HeldKey> { self.gradient.held_key(node) }
    fn active_editor(&self, node: accesskit::NodeId) -> Option<&ctk::TextField> { self.numbers.active_editor(node) }
    fn is_editing_part(&self, part: &PanelPart, node: accesskit::NodeId) -> bool {
        matches!(part, PanelPart::NumericReadout { id, .. } if self.numbers.is_editing_part(id, node))
    }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.numbers.state.ime_state() }



    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let props = &snapshot.document.layer_properties;
        let Some(layout) = PropertyPanelLayout::compute(body, props, ctx.theme) else { return; };

        ctx.with_scroll(layout.viewport, layout.content_height, |ctx, _| {
            let fb = snapshot.settings.localization.text(MessageId::WORKSPACE_PANEL_PROPERTIES);
            let title = if !props.title.is_empty() { props.title.as_str() } else if !props.name.is_empty() { props.name.as_str() } else { fb.as_ref() };
            ctx.text(layout.title, title, TextRole::Title, TextAlign::Start);
            let layer_id = props.layer.unwrap_or(0);
            if let Some(rect) = layout.layer_type {
                ctx.text(rect, &props.layer_type, TextRole::CaptionSecondary, TextAlign::Start);
            }
            if let (Some(rect), Some(menu)) = (layout.add_filter, &props.add_filter) {
                paint_context_menu_button(ctx, rect, layer_ui_kit::CapyMenuButton::Standard, Some("layer-add-filter-symbolic"), menu.title.as_str(), hash_key(("add-filter", layer_id)), props.enabled.then(|| menu.clone()));
            }

            for (action, rect) in layout.actions {
                if let Some((label, model)) = props.header_menu(action) {
                    let key = match action {
                        PropertyHeaderPart::Pages => hash_key(("property-page", layer_id)),
                        PropertyHeaderPart::Resource => hash_key(("property-resource", layer_id)),
                        PropertyHeaderPart::Group { id, .. } => hash_key(("property-group", layer_id, id)),
                        PropertyHeaderPart::Command { .. } => unreachable!(),
                    };
                    let class = if matches!(action, PropertyHeaderPart::Group { .. }) { layer_ui_kit::CapyMenuButton::Standard } else { layer_ui_kit::CapyMenuButton::ChoiceField };
                    paint_context_menu_button(ctx, rect, class, None, label, key, model);
                } else if let PropertyHeaderPart::Command { index: idx, .. } = action {
                    let a = &props.actions[idx];
                    let key = hash_key(("property-action", layer_id, idx));
                    let st = ctx.action_state(key, props.enabled);
                    ctx.control_button(rect, &a.label, true, st);
                    bind_panel_button(ctx, rect, key, UiAction::Effect { action: a.action.clone() }, &a.label, PanelButtonOptions { enabled: props.enabled, ..Default::default() });
                }
            }

            if let (Some(note), Some(nr)) = (&props.import_note, layout.import_note) {
                let report_key = hash_key(("property-import-report", note.layer));
                let report_st = ctx.action_state(report_key, true);
                let dismiss_key = hash_key(("property-import-note-dismiss", note.layer));
                let dismiss_st = ctx.action_state(dismiss_key, true);
                let (report_text, dismiss_text) = paint_property_import_note(
                    &mut ctx.paint,
                    ctx.theme,
                    nr,
                    &note.summary,
                    &note.report_label,
                    report_st,
                    &note.dismiss_label,
                    dismiss_st,
                );
                ctx.record(ElementKind::TextRun, nr.text, Some(&note.summary));
                ctx.record(ElementKind::TextRun, report_text, Some(note.report_label.as_ref()));
                bind_panel_button(
                    ctx,
                    nr.report,
                    report_key,
                    UiAction::ImportReport { action: ImportReportAction::Open },
                    &note.report_label,
                    PanelButtonOptions { author_id: Some("property-import-report"), enabled: true, ..Default::default() },
                );
                ctx.record(ElementKind::TextRun, dismiss_text, Some(note.dismiss_label.as_ref()));
                bind_panel_button(
                    ctx,
                    nr.dismiss,
                    dismiss_key,
                    UiAction::ImportReport { action: ImportReportAction::DismissLayerNote { layer: note.layer, document_epoch: ctx.snapshot.document.document_file.epoch } },
                    &note.dismiss_label,
                    PanelButtonOptions { author_id: Some("property-import-note-dismiss"), enabled: true, ..Default::default() },
                );
            }

            if let Some(rect) = layout.histogram {
                let series = snapshot.histograms.tonal_histogram.histogram_plot();
                paint_property_histogram(&mut ctx.paint, ctx.theme, rect, &series, !props.enabled);
                ctx.record(ElementKind::CustomDrawing, rect, None);
            }

            let mut curve_seq = 0;
            visit_property_controls(props, &m, layout.controls, |_, control, row, section| {
                let rects = PropertyControlRects::compute(row, control, &m, layout.choice_label_width);
                let (row_enabled, label) = (props.enabled && !control.disabled && props.layer.is_some(), control.label.as_str());
                if let Some((sec, rect)) = section {
                    ctx.text(rect, sec, TextRole::SectionHeading, TextAlign::Start);
                }
                let prop = PropertyBinding { layer: layer_id, epoch: props.epoch, trial_serial: None, control, enabled: row_enabled };
                let set_effect = |value| UiAction::Effect { action: EffectAction::Set { layer: layer_id, key: control.key.clone(), value } };
                if matches!(control.kind, PropertyKind::Toggle | PropertyKind::Choice { .. } | PropertyKind::Color { .. }) {
                    if row_enabled {
                        ctx.text(rects.label, label, TextRole::Body, TextAlign::Start);
                    } else {
                        layer_ui_kit::components::controls::paint_disabled_text(&mut ctx.paint, ctx.theme, rects.label, label, TextRole::Body, TextAlign::Start);
                        ctx.record(ElementKind::TextRun, rects.label, Some(label));
                    }
                }
                match &control.kind {
                    PropertyKind::Number { numeric } => {
                        self.numbers.paint_number(ctx, rects.primary, prop.number(numeric, label, ToolNumberStyle::Panel, true));
                    }
                    PropertyKind::Toggle => {
                        let (on, action) = prop.toggle();
                        let (sw_r, key) = (rects.primary, hash_key(("property-toggle", layer_id, control.key.as_str())));
                        let state = ctx.action_state(key, row_enabled);
                        paint_property_toggle(&mut ctx.paint, ctx.theme, sw_r, on, state);
                        ctx.record(ElementKind::Toggle, sw_r, None);
                        let author = ctx.declares_a11y().then(|| format!("property-{}", control.key));
                        bind_panel_button(ctx, sw_r, key, action, label, PanelButtonOptions {
                            author_id: author.as_deref(), role: Role::Switch, toggled: Some(on), enabled: row_enabled, ..Default::default()
                        });
                    }
                    PropertyKind::Choice { .. } if control.is_picker() => {
                        let author = ctx.declares_a11y().then(|| format!("property-{}", control.key));
                        prop.paint_button(ctx, rects.primary, hash_key(("property-picker", layer_id, control.key.as_str())), None, author.as_deref());
                        visit_font_notes(control, row, &m, |text, button, rect| {
                            if !button { return ctx.text_lines(rect, text, TextRole::CaptionSecondary, TextAlign::Start, Some(FONT_NOTE_LINES as u32)); }
                            let key = hash_key(("property-original-font", layer_id));
                            let state = ctx.action_state(key, row_enabled);
                            ctx.control_button(rect, text, true, state);
                            bind_panel_button(ctx, rect, key, FontRowView::use_original(layer_id), text, PanelButtonOptions { author_id: Some("property-original-font"), enabled: row_enabled, ..Default::default() });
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
                        paint_context_menu_button(ctx, rects.primary, layer_ui_kit::CapyMenuButton::ChoiceField, None, chosen, key, model);
                    }
                    PropertyKind::Color { .. } => {
                        let (swatch, bucket) = (rects.primary, rects.secondary);
                        prop.paint_color(ctx, swatch, hash_key(("property-color-edit", layer_id, control.key.as_str())), None);
                        if let (Some(br), Some(action)) = (bucket, &control.color_action) {
                            let key = hash_key(("property-color-bucket", layer_id, control.key.as_str()));
                            let caption = snapshot.settings.localization.text(MessageId::NATIVE_COLOR_USE_SELECTED);
                            paint_panel_icon_button(ctx, br, key, action.clone(), &caption,
                                PanelButtonOptions { enabled: row_enabled, ..Default::default() }, PanelIcon::Standard("layer-fill-symbolic"));
                        }
                    }
                    PropertyKind::Curve => {
                        let node = ctx.scoped_node(NodeId(CURVE_PLOT_BASE + curve_seq));
                        if prop.paint_curve(ctx, rects.primary, props.curve_white, node, format!("property-{}-curve", control.key)) {
                            curve_seq += 1;
                        }
                        ctx.text(rects.label, label, TextRole::CaptionSecondary, TextAlign::Start);
                    }
                    PropertyKind::Gradient => {
                        self.gradient.paint(ctx, row, control, &self.numbers, row_enabled);
                    }
                    PropertyKind::Action { .. } => {
                        let author = ctx.declares_a11y().then(|| format!("property-{}", control.key));
                        prop.paint_button(ctx, rects.primary, hash_key(("property-action", layer_id, control.key.as_str())), None, author.as_deref());
                    }
                }
            });
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        let (gradient, curve_drag, points) = (&mut self.gradient, &mut self.curve_drag, &mut self.curve_points);
        self.numbers.dispatch(&mut self.sliders, Some(&mut self.scroll), event, |_, event| {
            gradient.event(event).or_else(|| Self::curve_event(curve_drag, points, event))
        })
    }
}

#[cfg(test)]
mod tests {
    use ctk::{Component, ComponentInput, Components, LeafOffers, MouseButton, OwnedHits, PointerEvent, PointerPhase, ScrollAreaKey, TapBinding, UpdateOp};
    use super::*;

    struct CurveComp {
        part: PanelPart,
        rect: Rect,
    }
    struct CurveCtx {
        panel: PropertiesPanel,
        seq: u64,
        bubbles: layer_ui_kit::components::bubble::BubbleInteraction,
        parts: crate::targets::ScenePartTables,
        hits: crate::hit::SceneHits,
        nodes: crate::targets::ScrollBindings,
        mount: ctk::MountId,
    }
    impl Component for CurveComp {
        type Key = u8;
        type Target = u8;
        type Msg = AppIntent;
        type BuildCtx<'a> = ();
        type EventCtx<'a> = CurveCtx;
        fn key(&self) -> u8 { 1 }
        fn build(&mut self, _: &mut ctk::BuildInputs<'_, '_, Self>, _: &mut ctk::PaintCtx<'_, u8, u8>) {}
        fn gesture_offers(_: &Self::EventCtx<'_>, _: &u8, _: &PointerEvent, _: Rect) -> LeafOffers {
            LeafOffers::from(ctk::GestureOffers::direct_surface())
                .with_tap(TapBinding::CONTROL.within(layer_ui::CURVE_PICK_RADIUS_FINGER, layer_ui::CURVE_PICK_RADIUS_PRECISE))
        }
        fn handle(&mut self, ctx: &mut Self::EventCtx<'_>, _: Option<&ctk::RoutedHit<u8, u8>>, _: Rect, input: ComponentInput<'_, u8, u8>) -> Update<AppIntent> {
            let ComponentInput::Pointer(ev, _) = input else { return Update::ignored() };
            let pctx = crate::panels::PanelEventCtx {
                panel_mount: ctx.mount, is_primary: true, snapshot: None, live_snapshot: None, live_layout: None,
                hits: &ctx.hits, parts: &ctx.parts, scroll_offsets: &[], scroll_bindings: &ctx.nodes, outer_scroll: None, scale: 1.0,
                next_action_seq: &mut ctx.seq, bubbles: &mut ctx.bubbles, control_surface: None, bar_slot: None,
            };
            PropertiesPanel::curve_pointer(&mut ctx.panel.curve_drag, &mut ctx.panel.curve_points, ev, Some(&self.part), self.rect, &pctx)
                .unwrap_or_else(Update::ignored)
        }
    }

    #[test]
    fn pointer_leave_cancels_active_curve_drag_instead_of_wedging() {
        let plot_r = Rect::new(10.0, 20.0, 120.0, 124.0);
        let part = PanelPart::CurvePlot { layer_id: 9, key: "rgb".into(), label: "RGB".into(), epoch: 4, inset: 0.0, points: 2 };
        let mut comps = Components::new(layer_ui::CAPY_CORNER_CURVE);
        let mut init = Some(CurveComp { part, rect: plot_r });
        comps.sync_order(&[1], |_| init.take().unwrap());
        let mut hits = OwnedHits::new(layer_ui::CAPY_CORNER_CURVE);
        hits.push(plot_r, false, None, 1u8, 1u8);
        let mut ctx = CurveCtx {
            panel: PropertiesPanel::new(ScrollAreaKey(3), None),
            seq: 1,
            bubbles: layer_ui_kit::components::bubble::BubbleInteraction::default(),
            parts: crate::targets::ScenePartTables::default(),
            hits: crate::hit::SceneHits::new(layer_ui::CAPY_CORNER_CURVE),
            nodes: crate::targets::ScrollBindings::default(),
            mount: ctk::MountId::new(ctk::WidgetId::next(), ctk::MountGeneration::INITIAL),
        };
        let down = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [40.0, 60.0], [400.0, 400.0], 0);
        let u1 = comps.route_pointer(&mut ctx, &hits, down);
        assert!(ctx.panel.has_extra_interaction() && u1.ops.iter().any(|op| matches!(op, UpdateOp::Intent(_))));

        let leave = PointerEvent::mouse(MouseButton::Primary, PointerPhase::Leave, [40.0, 60.0], [400.0, 400.0], 10);
        let u2 = comps.route_pointer(&mut ctx, &hits, leave);
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui { action: UiAction::Control { input: layer_ui::ControlInput::Cancel { .. } }, .. })))));
        assert!(!ctx.panel.has_extra_interaction());

        let is_remove = |op: &UpdateOp<AppIntent>| match op {
            UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui {
                action: UiAction::CurveEditor { action: CurveEditorAction::RemoveAt { point_count: Some(2), first_point: Some(_), .. }, .. },
                ..
            })) => true,
            UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui {
                action: UiAction::Control {
                    input: layer_ui::ControlInput::DoubleTap { action, .. },
                },
                ..
            })) => matches!(
                action.as_ref(),
                UiAction::CurveEditor { action: CurveEditorAction::RemoveAt { point_count: Some(2), first_point: Some(_), .. }, .. }
            ),
            _ => false,
        };
        let u3 = comps.route_pointer(&mut ctx, &hits, PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [40.0, 60.0], [400.0, 400.0], 20));
        assert!(!u3.ops.iter().any(is_remove));
        let u4 = comps.route_pointer(&mut ctx, &hits, PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [40.0, 60.0], [400.0, 400.0], 30));
        assert!(!u4.ops.iter().any(is_remove));

        let u5 = comps.route_pointer(&mut ctx, &hits, PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [40.0, 60.0], [400.0, 400.0], 40));
        assert!(!u5.ops.iter().any(is_remove));
        let removed = comps.route_pointer(&mut ctx, &hits, PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [40.0, 60.0], [400.0, 400.0], 50));
        assert!(removed.ops.iter().any(is_remove), "double tap removes on second release");
        assert!(!ctx.panel.has_extra_interaction());
    }
}
