use accesskit::{NodeId, Role};
use ctk::a11y::focusable_node;
use ctk::{
    ImeCursorState, PointerEvent, PointerPhase, ScrollAreaKey, ScrollView, SliderGroup, ToggleSwitch, Update,
    hash_key,
};
use ctk_scene::{CursorIcon, Rect, TextAlign};
use layer_core::EffectValue;
use layer_ui::{
    ContactPhase, ContextMenu, CurveEditorAction, CurveEditorTarget, EffectAction,
    LayerPropertiesView, MessageId, Panel, PanelScrollMeasurement, PropertyActionView, PropertyKind, PropertyColorTarget, UiAction,
};
use layer_ui_kit::CapyClass;
use layer_ui_kit::components::charts::{
    CurvePlotSpec, HdrSwatchTileSpec, hdr_headroom, paint_curve_plot, paint_hdr_swatch_tile,
    properties_content_height, properties_swatch_rect,
    properties_toggle_rect,
};
use layer_ui_kit::components::controls::{TextRole, gradient_editor_height};
use layer_ui_kit::metrics::properties::*;

use crate::SliderId;
use crate::a11y::CURVE_PLOT_BASE;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, NumericPanelControls, PanelEvent, PanelMeasureContext, PanelModule, PanelPart,
    dispatch_standard_panel_event, handle_scroll_view_pointer, handle_scrollbar_pointer,
    handle_slider_group_pointer, linear_srgb_from_rgb_color, menu_choice, paint_context_menu_button, handle_menu_pointer, bind_panel_button, PanelButtonOptions,
};

enum HeaderAction<'a> {
    Pages,
    Resource,
    Group { id: &'static str, label: &'a str },
    Command(usize, &'a PropertyActionView),
}

pub(crate) fn measure_properties(ctx: &PanelMeasureContext<'_>) -> f32 {
    let props = &ctx.snapshot.document.layer_properties;
    let (_, rows) = header_actions(props, ctx.inner_width, ctx.metrics);
    ctx.metrics.spacing.panel_inset * 2.0 + properties_content_height(props, ctx.metrics, rows)
}

fn header_actions<'a>(props: &'a LayerPropertiesView, width: f32, m: &layer_ui_kit::CapyMetrics) -> (Vec<(HeaderAction<'a>, Rect)>, usize) {
    let mut items = Vec::new();
    if props.pages.len() > 1 { items.push((HeaderAction::Pages, (width * PAGE_MENU_WIDTH_RATIO).clamp(PAGE_MENU_MIN_WIDTH, PAGE_MENU_MAX_WIDTH))); }
    if props.resource_label.is_some() { items.push((HeaderAction::Resource, width)); }
    let mut groups = Vec::new();
    for (i, action) in props.actions.iter().enumerate() {
        if matches!(action.action, EffectAction::LookupPreset { .. }) { continue; }
        let label = action.group.as_ref().map_or(&action.label, |g| &g.label);
        let w = (label.chars().count() as f32 * ACTION_BTN_CHAR_WIDTH + ACTION_BTN_PAD_X).clamp(ACTION_BTN_MIN_WIDTH, ACTION_BTN_MAX_WIDTH);
        if let Some(group) = &action.group {
            if groups.contains(&group.id) { continue; }
            groups.push(group.id);
            items.push((HeaderAction::Group { id: group.id, label: &group.label }, w + m.icon.sm));
        } else {
            items.push((HeaderAction::Command(i, action), w));
        }
    }
    let (mut x, mut row) = (0.0, 0usize);
    let mut rects = Vec::with_capacity(items.len());
    for (item, desired) in items {
        let w = desired.min(width);
        if x > 0.0 && x + w > width { x = 0.0; row += 1; }
        let r = Rect::new(x, row as f32 * (m.control_height + m.spacing.md), w, m.control_height);
        rects.push((item, r));
        x += w + m.spacing.sm;
    }
    let count = if rects.is_empty() { 0 } else { row + 1 };
    (rects, count)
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
    pub(crate) fn has_extra_interaction(&self) -> bool { self.curve_drag.is_some() || self.gradient.dragging() || self.numbers.state.has_active_drag() }
    pub(crate) fn extra_revision(&self) -> u64 { self.numbers.revision }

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
    fn active_editor(&self, node: accesskit::NodeId) -> Option<&ctk::InlineTextEditor> { self.numbers.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.numbers.state.ime_state() }


    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        (measure_properties(ctx), Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        self.numbers.scope(ctx);
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let (m, snapshot) = (ctx.theme.metrics, ctx.snapshot);
        let pad = m.spacing.panel_inset;
        let viewport = Rect::new(body.x + pad, body.y + pad, (body.width - pad * 2.0).max(MIN_VIEWPORT_SIZE), (body.height - pad * 2.0).max(MIN_VIEWPORT_SIZE));
        let (inner_w, props, row_step) = (viewport.width, &snapshot.document.layer_properties, m.control_height + m.spacing.md);
        let has_type_row = !props.layer_type.is_empty() || props.add_filter.is_some();
        let (actions, action_rows) = header_actions(props, inner_w, &m);
        let content_h = properties_content_height(props, &m, action_rows).max(viewport.height);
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
                    paint_context_menu_button(ctx, Rect::new(viewport.max_x() - btn_w, y, btn_w, m.control_height), Some("layer-add-filter-symbolic"), menu.title.as_str(), hash_key(("add-filter", layer_id)), props.enabled.then(|| menu.clone()));
                }
                y += row_step;
            }

            for (action, rect) in actions {
                let rect = rect.translate(viewport.x, y);
                match action {
                    HeaderAction::Pages => {
                        let cur = props.page.as_deref().and_then(|id| props.pages.iter().position(|p| p.id == id)).unwrap_or(0);
                        let label = props.pages.get(cur).map_or("", |p| p.label.as_str());
                        let model = props.enabled.then(|| ContextMenu {
                            title: label.into(),
                            sections: vec![props.pages.iter().enumerate().map(|(i, page)| menu_choice(&page.label, UiAction::Effect { action: EffectAction::SelectPage { layer: layer_id, page: page.id.clone() } }, i == cur)).collect()],
                        });
                        paint_context_menu_button(ctx, rect, None, label, hash_key(("property-page", layer_id)), model);
                    }
                    HeaderAction::Resource => {
                        let title = props.resource_label.as_deref().unwrap_or_default();
                        let label = props.resource_selection.and_then(|idx| props.actions.get(idx)).map(|a| a.label.as_str())
                            .or(props.resource_name.as_deref()).unwrap_or(title);
                        let model = props.enabled.then(|| ContextMenu {
                            title: title.into(),
                            sections: vec![props.actions.iter().enumerate().filter(|(_, act)| matches!(act.action, EffectAction::LookupPreset { .. }))
                                .map(|(idx, act)| menu_choice(&act.label, UiAction::Effect { action: act.action.clone() }, props.resource_selection == Some(idx))).collect()],
                        });
                        paint_context_menu_button(ctx, rect, None, label, hash_key(("property-resource", layer_id)), model);
                    }
                    HeaderAction::Group { id, label } => {
                        let model = props.enabled.then(|| ContextMenu {
                            title: label.into(),
                            sections: vec![props.actions.iter().filter(|a| a.group.as_ref().is_some_and(|g| g.id == id)).map(|a| {
                                layer_ui::ContextMenuItem::command(&a.label, UiAction::Effect { action: a.action.clone() })
                            }).collect()],
                        });
                        paint_context_menu_button(ctx, rect, None, label, hash_key(("property-group", layer_id, id)), model);
                    }
                    HeaderAction::Command(idx, a) => {
                        let key = hash_key(("property-action", layer_id, idx));
                        let st = ctx.action_state(key, props.enabled);
                        ctx.control_button(rect, &a.label, true, st);
                        bind_panel_button(ctx, rect, key, UiAction::Effect { action: a.action.clone() }, &a.label, PanelButtonOptions { enabled: props.enabled, ..Default::default() });
                    }
                }
            }
            y += action_rows as f32 * row_step;

            let (mut last_section, mut curve_seq) = (None, 0);
            for (ci, control) in props.controls.iter().enumerate() {
                let (row_enabled, label) = (props.enabled && !control.disabled && props.layer.is_some(), control.label.as_str());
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
                        ctx.numeric_slider_enabled(id, label, numeric, value, full(y, NUMBER_ROW_HEIGHT), row_enabled);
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
                        let key = hash_key(("property-choice", layer_id, control.key.as_str()));
                        let model = (row_enabled && !options.is_empty()).then(|| ContextMenu {
                            title: control.label.to_string(),
                            sections: vec![options.iter().enumerate().map(|(i, label)| menu_choice(label.to_string(), set_effect(EffectValue::Choice(i as u32)), i == idx)).collect()],
                        });
                        paint_context_menu_button(ctx, dd_r, None, chosen, key, model);
                        y += row_step;
                    }
                    PropertyKind::Color { .. } => {
                        label_row(ctx, y, (inner_w - COLOR_TRAIL_RESERVE).max(COLOR_LABEL_MIN_WIDTH), label);
                        let sw_r = properties_swatch_rect(viewport.max_x(), y, &m);
                        let lin = match control.value { EffectValue::Color(c) => Some(linear_srgb_from_rgb_color(c)), _ => None };
                        let (swatch, bucket) = if control.color_action.is_some() {
                            let width = m.control_height;
                            (Rect::new(sw_r.x - width - m.spacing.xs, sw_r.y, sw_r.width, sw_r.height),
                                Some(Rect::new(sw_r.max_x() - width, y, width, m.control_height)))
                        } else { (sw_r, None) };
                        let swatch_key = hash_key(("property-color-edit", layer_id, control.key.as_str()));
                        let enabled = props.enabled && !control.disabled && props.layer.is_some() && lin.is_some();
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
                            let st = ctx.action_state(key, row_enabled);
                            ctx.icon_button(ElementKind::Button, br, m.radius.control, "layer-fill-symbolic", m.icon.md, st, false);
                            let caption = snapshot.settings.localization.text(MessageId::NATIVE_COLOR_USE_SELECTED);
                            bind_panel_button(ctx, br, key, action.clone(), &caption, PanelButtonOptions { enabled: row_enabled, ..Default::default() });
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
                        let height = gradient_editor_height(&m);
                        self.gradient.paint(ctx, full(y, height), control, &self.numbers, row_enabled);
                        y += height;
                    }
                }
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(upd) = self.numbers.pointer(&mut self.sliders, event, part, hit_rect, ctx) { return upd; }
                let mut combined = if event.phase == PointerPhase::Down { self.numbers.blur(&mut self.sliders, || ctx.alloc_action_seq()) } else { Update::ignored() };
                let next = self.gradient.pointer(event, part, hit_rect)
                    .or_else(|| handle_slider_group_pointer(&mut self.sliders, event, part, hit_rect, ctx))
                    .or_else(|| handle_menu_pointer(event, part, hit_rect, ctx))
                    .or_else(|| self.curve_pointer(event, part, hit_rect))
                    .unwrap_or_else(|| handle_scrollbar_pointer(&mut self.scroll, event, part)
                        .unwrap_or_else(|| handle_scroll_view_pointer(&mut self.scroll, event, part, ctx)));
                combined.merge(next);
                combined
            }
            PanelEvent::Key { key, focused, ctx } => {
                let update = self.gradient.key(key, focused, ctx);
                if update.consumed { update } else { self.numbers.key(&mut self.sliders, key, focused, ctx) }
            }
            PanelEvent::Scroll { delta, modifiers, part } => self.numbers.wheel(&mut self.sliders, delta, modifiers, part)
                .unwrap_or_else(|| dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Scroll { delta, modifiers, part })),
            PanelEvent::Ime(ime) => self.numbers.ime(&mut self.sliders, ime),
            PanelEvent::FocusLost(node) => self.numbers.focus_lost(&mut self.sliders, node),
            PanelEvent::Cancel => {
                let mut resp = self.numbers.cancel(&mut self.sliders);
                resp.merge(self.gradient.cancel());
                resp.merge(dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Cancel));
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
        assert!(u2.ops.iter().any(|op| matches!(op, UpdateOp::Intent(AppIntent::Session(crate::SessionCommand::Ui(UiAction::CurveEditor { action: CurveEditorAction::Contact { phase: ContactPhase::Cancel, .. }, .. }))))));
    }
}
