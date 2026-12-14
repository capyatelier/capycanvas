use ctk::{
    ImeCursorState, Interaction,
    PointerPhase, ScrollAreaKey, ScrollView, SliderGroup,
    Update, hash_key,
};
use ctk_scene::{CursorIcon, Radii, Rect, TextAlign};
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{
    NumericControl, NumericKind, Panel, UiAction,
};
use layer_ui_kit::components::controls::{
    TextRole, ToolChoiceItem, ToolChoices, ToolField, ToolNumberStyle, ToolSettingsList,
    labeled_control_rows,
};
use layer_ui_kit::components::number_row::{
    NumberRow, NumberRowLayout, NumberRowMode,
};

use crate::SliderId;
use crate::a11y::slider_input_node_id;
use crate::inventory::ElementKind;
use crate::panel_ctx::PanelContentContext;
use crate::panels::{
    AppIntent, AppSliderGroup, NumericPanelControls, PanelEvent,
    PanelModule, PanelPart, PanelPartKey,
    dispatch_standard_panel_event, paint_labeled_context_menu_button, paint_tool_choice_menu, paint_tool_controls,
};

fn tool_list(snapshot: &layer_ui::UiSnapshot, width: f32, gap: f32) -> ToolSettingsList<'_> {
    ToolSettingsList::new(&snapshot.tool_panel.rows, width, gap)
}

pub(crate) fn choice_action(choice: ToolChoiceItem<'_>) -> UiAction {
    match choice {
        ToolChoiceItem::Choice(i) => i.action.clone(),
        ToolChoiceItem::Command(i) => UiAction::Invoke { command: i.id },
        ToolChoiceItem::Panel(i) => i.action.clone(),
    }
}

pub(crate) fn tool_choice_menu<'a>(label: &str, items: impl Iterator<Item = ToolChoiceItem<'a>> + Clone) -> Option<layer_ui::ContextMenu> {
    if !items.clone().any(ToolChoiceItem::enabled) { return None; }
    Some(layer_ui::ContextMenu { title: label.to_owned(), sections: vec![items.map(|item| {
        let mut choice = layer_ui::ContextMenuItem::command(item.label(), choice_action(item)).radio(item.selected());
        choice.enabled = item.enabled();
        choice.icon = item.icon().map(Into::into);
        choice
    }).collect()] })
}

const DYNAMICS_SURFACE: u64 = 0x7072_6573_7375_7265;

pub struct ToolSettingsPanel {
    dynamics: ctk::Popover<&'static str>,
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView,
    controls: NumericPanelControls,
    gradient: super::gradient::GradientEditor,
}

impl ToolSettingsPanel {
    pub fn new(scroll_key: ScrollAreaKey, secondary: Option<ctk::MountId>) -> Self {
        Self {
            dynamics: ctk::Popover::default(),
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting(_) | SliderId::GradientPosition { target: layer_ui::GradientDestination::Tool { .. }, .. })).with_hold_precision(),
            scroll: ScrollView::new(scroll_key),
            controls: NumericPanelControls::new(Panel::ToolSettings, secondary), gradient: Default::default(),
        }
    }

    pub(super) fn dynamics_opener(&self, mount: ctk::MountId, primary: bool) -> Option<accesskit::NodeId> {
        let key = PanelPartKey::Local(hash_key(("tool-setting-inputs", SliderId::ToolSetting(self.dynamics.open_key()?))));
        let node = crate::panel_ctx::panel_button_base_node(Panel::ToolSettings, &key)?;
        Some(crate::panel_ctx::scoped_panel_node((!primary).then_some(mount), node))
    }

    pub(super) fn dismiss_dynamics(&mut self, mount: ctk::MountId, generation: Option<u64>) -> bool {
        self.dynamics.dismiss(mount, generation) && self.cancel_dynamics_edit()
    }

    fn close_dynamics(&mut self) -> bool { self.dynamics.close() && self.cancel_dynamics_edit() }

    fn cancel_dynamics_edit(&mut self) -> bool {
        let _ = self.controls.state.cancel();
        true
    }
}

pub(super) fn content_height(snapshot: &layer_ui::UiSnapshot, width: f32, metrics: &layer_ui_kit::CapyMetrics) -> f32 {
    metrics.spacing.panel_inset * 2. + tool_list(snapshot, width, metrics.spacing.sm).height()
}

impl PanelModule for ToolSettingsPanel {
    fn extra_revision(&self) -> u64 { self.controls.revision.wrapping_add(self.dynamics.revision()) }
    fn has_extra_interaction(&self) -> bool { self.controls.state.has_active_drag() || self.gradient.dragging() }
    fn held_key(&self, node: accesskit::NodeId) -> Option<&ctk::HeldKey> { self.gradient.held_key(node) }
    fn active_editor(&self, node: accesskit::NodeId) -> Option<&ctk::TextField> { self.controls.active_editor(node) }
    fn ime_state(&mut self) -> Option<ImeCursorState> { self.controls.state.ime_state() }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        let Some(viewport) = ToolSettingsList::viewport(body) else { return };
        let m = ctx.theme.metrics;
        let (rows, scroll_viewport, footer) =
            tool_list(ctx.snapshot, viewport.width, m.spacing.sm).split_pinned_footer(viewport);

        let opener = ctx.with_scroll(scroll_viewport, rows.height(), |ctx, scope| {
            let mut opener = None;
            rows.fields(scroll_viewport, scope.offset_y, &m, |idx, r, field| {
                if let Some((id, anchor)) = self.controls.paint_field(ctx, None, idx, r, field, Some(&self.gradient))
                    && Some(id) == self.dynamics.open_key() {
                    let anchor = anchor.translate(0., -scope.offset_y);
                    if !anchor.intersect(scroll_viewport).is_empty() { opener = Some((id, anchor)); }
                }
            });
            opener
        });
        if let Some((footer_idx, footer_row, footer_rect)) = footer {
            layer_ui_kit::components::controls::place_tool_row(footer_row, footer_rect, &m, |bounds, field| {
                self.controls.paint_field(ctx, None, footer_idx, bounds, field, Some(&self.gradient));
            });
        }
        if let Some((id, anchor)) = opener && let Some(setting) = ctx.snapshot.brush.tool_panel_settings().find(|s| s.id == id) {
            let loc = &ctx.snapshot.settings.localization;
            let vp = Rect::from_size(ctx.viewport);
            let generation = self.dynamics.generation(ctx.panel_mount);
            ctx.with_overlay(Some(generation), |ctx| {
                let title = loc.text(layer_ui::MessageId::BRUSH_SETTINGS_PEN_DYNAMICS);
                let popup = layer_ui_kit::components::number_row::PenDynamicsPopover::paint(&mut ctx.paint, ctx.theme, anchor, vp, &title, setting);
                ctx.bind_popover(popup.outline, anchor, generation, DYNAMICS_SURFACE);
                for (i, dynamic) in setting.details.dynamics.iter().enumerate() {
                    let amount = &dynamic.setting;
                    let rect = popup.row(i);
                    if rect.is_empty() { continue; }
                    self.controls.paint_number(ctx, rect, BoundNumber { id: SliderId::ToolSetting(amount.id), label: &amount.label, tooltip: &amount.details.description,
                        numeric: &amount.numeric, value: amount.value, style: ToolNumberStyle::Inline, dynamics: None, reset: None, enabled: true });
                }
            });
        }
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        if let PanelEvent::Reconcile { snapshot, .. } = &event && self.dynamics.open_key().is_some_and(|id|
            !snapshot.brush.tool_panel_settings().any(|s| s.id == id && !s.details.dynamics.is_empty())) {
            self.close_dynamics();
        }
        if let PanelEvent::Activate { part: PanelPart::LocalButton { key }, ctx, .. } = &event
            && let Some(setting) = ctx.snapshot.and_then(|s| s.brush.tool_panel_settings().find(|setting|
                !setting.details.dynamics.is_empty() && hash_key(("tool-setting-inputs", SliderId::ToolSetting(setting.id))) == *key)) {
            let same = self.dynamics.open_key() == Some(setting.id);
            self.close_dynamics();
            if !same { self.dynamics.open(setting.id); }
            return Update::consumed().with_rebuild();
        }
        self.controls.dispatch(&mut self.sliders, Some(&mut self.scroll), event, |_, e| match e {
            PanelEvent::Pointer { part: Some(PanelPart::Local { key: DYNAMICS_SURFACE }), .. } => Some(Update::consumed()),
            _ => self.gradient.event(e),
        })
    }
}

pub(super) struct PendingNumericEvent {
    blur: Update<AppIntent>,
    focus: Option<accesskit::NodeId>,
}

impl PendingNumericEvent {
    pub fn finish(mut self, handled: Update<AppIntent>) -> Update<AppIntent> {
        self.blur.merge(handled);
        if self.blur.consumed && let Some(node) = self.focus { self.blur.push_focus(node); }
        self.blur
    }
}

impl NumericPanelControls {
    pub(super) fn begin_event(&mut self, sliders: &mut AppSliderGroup, event: &mut PanelEvent<'_, '_>)
        -> std::ops::ControlFlow<Update<AppIntent>, PendingNumericEvent> {
        let mut pending = PendingNumericEvent { blur: Update::ignored(), focus: None };
        if matches!(event, PanelEvent::Pointer { .. }) {
            if let Some(result) = self.input(sliders, event) { return std::ops::ControlFlow::Break(result); }
            if let PanelEvent::Pointer { event, part, ctx, .. } = event && event.phase == PointerPhase::Down {
                if let Some(blur) = self.state.handle_focus_lost() { pending.blur = self.apply(sliders, blur, || ctx.alloc_action_seq()); }
                if let Some(PanelPart::Slider { id, .. }) = part { pending.focus = Some(self.slider_node(id)); }
            }
        }
        std::ops::ControlFlow::Continue(pending)
    }

    pub(crate) fn dispatch(
        &mut self, sliders: &mut AppSliderGroup, scroll: Option<&mut ScrollView>, mut event: PanelEvent<'_, '_>,
        specific: impl FnOnce(&mut AppSliderGroup, &mut PanelEvent<'_, '_>) -> Option<Update<AppIntent>>,
    ) -> Update<AppIntent> {
        let pending = match self.begin_event(sliders, &mut event) {
            std::ops::ControlFlow::Break(handled) => return handled,
            std::ops::ControlFlow::Continue(pending) => pending,
        };
        let handled = specific(sliders, &mut event).or_else(|| match event {
            PanelEvent::Pointer { .. } => None,
            _ => self.input(sliders, &mut event),
        }).unwrap_or_else(|| dispatch_standard_panel_event(scroll, Some(sliders), event));
        pending.finish(handled)
    }
}

pub(crate) struct BoundNumber<'a> {
    pub id: SliderId,
    pub label: &'a str,
    pub tooltip: &'a str,
    pub numeric: &'a NumericControl,
    pub value: f32,
    pub style: ToolNumberStyle,
    pub dynamics: Option<&'a layer_ui::ToolSettingDetails>,
    pub reset: Option<&'a layer_ui::ToolPanelReset>,
    pub enabled: bool,
}

fn paint_reset_dot(ctx: &mut PanelContentContext<'_>, label: Rect, after: f32, reset: &layer_ui::ToolPanelReset, key: u64, enabled: bool) {
    let target = layer_ui_kit::components::controls::reset_dot_target(ctx.theme, label, after);
    let state = ctx.interaction_for_action(key, None);
    layer_ui_kit::components::controls::paint_reset_dot(&mut ctx.paint, ctx.theme, target, state);
    super::bind_panel_button(ctx, target, key, reset.action.clone(), &reset.tooltip, super::PanelButtonOptions { enabled, ..Default::default() });
}

impl NumericPanelControls {
    pub(super) fn paint_field(&self, ctx: &mut PanelContentContext<'_>, tile: Option<u32>, row: usize, rect: Rect,
        field: ToolField<'_>, gradient: Option<&super::gradient::GradientEditor>) -> Option<(&'static str, Rect)> {
        let key = |kind, item| match (tile, item) {
            (Some(tile), Some(i)) => hash_key((kind, tile, row, i)),
            (Some(tile), None) => hash_key((kind, tile, row)),
            (None, Some(i)) => hash_key((kind, row, i)),
            (None, None) => hash_key((kind, row)),
        };
        match field {
            ToolField::Text(label, role) => ctx.text(rect, label, role, TextAlign::Start),
            ToolField::Caption(label, reset) => {
                ctx.text(rect, label, TextRole::CaptionSecondary, TextAlign::Start);
                let (style, _) = TextRole::CaptionSecondary.resolve(ctx.theme);
                let after = rect.x + ctx.paint.measure_text(label, style, Some(rect.width)).width.ceil();
                paint_reset_dot(ctx, rect, after, reset, key(11, None), true);
            }
            ToolField::Number(setting, style, reset) => {
                let tooltip = match style {
                    ToolNumberStyle::Panel if !setting.details.description.is_empty() => setting.details.description.clone(),
                    _ => setting.tooltip_localized(&ctx.snapshot.settings.localization),
                };
                let anchor = self.paint_number(ctx, rect, BoundNumber { id: SliderId::ToolSetting(setting.id), label: &setting.label, tooltip: &tooltip,
                    numeric: &setting.numeric, value: setting.value, style, dynamics: matches!(style, ToolNumberStyle::Panel).then_some(&setting.details), reset, enabled: true });
                return anchor.map(|rect| (setting.id, rect));
            }
            ToolField::Range(label, bounds, vertical) => self.paint_range(ctx, label, bounds, rect, vertical),
            ToolField::Gradient(control) => {
                if let Some(editor) = gradient { editor.paint(ctx, rect, control, self, !control.disabled); }
                else {
                    let default = GradientDefinition::default();
                    let value = match &control.value { EffectValue::Gradient(g) => g, _ => &default };
                    ctx.gradient_bar(rect, Radii::uniform(ctx.theme.metrics.radius.control), value, None, Interaction::NONE);
                    ctx.record(ElementKind::CustomDrawing, rect, None);
                }
            }
            ToolField::Buttons(items, style, kind) => paint_tool_controls(ctx, rect, style, items.iter(),
                |i| key(kind, (!matches!(items, ToolChoices::One(_))).then_some(i))),
            ToolField::Menu(label, items, kind, class) => paint_tool_choice_menu(ctx, rect, class, label, key(kind, None), items.iter()),
            ToolField::Choices(choices) => {
                let rows = labeled_control_rows(&ctx.paint, ctx.theme, rect, choices.iter().map(|choice| choice.label.as_ref()));
                for (choice, (caption, button)) in choices.iter().zip(rows) {
                    ctx.text(caption, &choice.label, TextRole::Body, TextAlign::Start);
                    let Some(selected) = choice.items.iter().find(|item| item.selected).or_else(|| choice.items.first()) else { continue };
                    let menu = tool_choice_menu(&choice.label, ToolChoices::Items(&choice.items).iter());
                    paint_labeled_context_menu_button(ctx, button, layer_ui_kit::CapyMenuButton::ChoiceField, None, [&selected.label, &choice.label], hash_key(("color-picker", choice.id)), menu);
                }
            }
            ToolField::SelectMenu(label) => {
                let menu = ctx.snapshot.application_menu(layer_ui::ApplicationMenu::Select).cloned();
                paint_labeled_context_menu_button(ctx, rect, layer_ui_kit::CapyMenuButton::ChoiceField, None, [label, label], key(10, None), menu);
            }
        }
        None
    }

    pub(crate) fn paint_number(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, control: BoundNumber<'_>) -> Option<Rect> {
        self.paint_number_bound(ctx, rect, control, true)
    }

    pub(super) fn paint_number_bound(&self, ctx: &mut PanelContentContext<'_>, rect: Rect, control: BoundNumber<'_>, bind: bool) -> Option<Rect> {
        let BoundNumber { id, label, tooltip, numeric, value, style, dynamics, reset, enabled } = control;
        let (value, fill, mut text, mut state) = ctx.slider_eval(&id, numeric, value);
        let compact = matches!(style, ToolNumberStyle::Compact { .. });
        if compact || matches!(style, ToolNumberStyle::Toolbar { .. }) { text = numeric.compact_text(f64::from(value)); }
        let readout = ctx.scoped_node(slider_input_node_id(ctx.panel, &id));
        let part = PanelPart::NumericReadout { id: id.clone(), numeric: numeric.clone(), value };
        let editor = bind.then(|| self.state.editing_field(&id)).flatten();
        let mut field_state = ctx.interaction_for(&part, Some(readout));
        if matches!(style, ToolNumberStyle::Panel) && numeric.kind == NumericKind::Dial {
            state = ctx.interaction_for_part(&PanelPartKey::NumericDial(id.clone()), Some(readout));
            if editor.is_none() && self.state.focused_control() == Some(&id) { field_state = field_state.with(Interaction::FOCUS_VISIBLE, false); }
        }
        let mut layout = NumberRowLayout::for_control(&ctx.paint, ctx.theme, style, rect, numeric, (label, editor.is_none().then_some(text.as_str())), state);
        let dot_reserve = reset.map_or(0.0, |_| ctx.theme.metrics.form.change_button + 2.0);
        let mut caption = Rect { width: (layout.label_rect.width - dot_reserve).max(0.0), ..layout.label_rect };
        let suffix = dynamics.and_then(|details| {
            let button = layer_ui_kit::components::number_row::PenDynamicsButton::place(
                &ctx.paint, ctx.theme, &mut caption, label, details)?;
            Some((button, details))
        });
        layout.label_rect = caption;
        let track = layout.track_rect.unwrap_or(rect);
        let vertical = matches!(style, ToolNumberStyle::Compact { vertical: true, .. });
        let offset = ctk::slider_thumb_offset(track, vertical, fill);
        let thumb = if bind { ctx.slider_thumb(&id, offset) } else {
            state = Interaction::NONE;
            field_state = Interaction::NONE;
            ctx.paint.alloc_transform(ctx.allocator, crate::property_nodes::PropertyTarget::SliderMirror(ctx.panel_mount, id.clone()), offset, [1., 1.])
        };
        let row = NumberRow { layout, label, readout: &text, slider: layer_ui_kit::CapySlider::Labeled, mode: NumberRowMode::for_control(style, numeric, fill, value, thumb),
            row_state: state.with(Interaction::DISABLED, !enabled), readout_state: field_state.with(Interaction::DISABLED, !enabled), editor: editor.map(|(field, _)| field), invalid: editor.is_some_and(|(_, bad)| bad) };
        row.paint(&mut ctx.paint, ctx.theme);
        row.inventory(rect, |kind, bounds, text| ctx.record(kind, bounds, text));
        let anchor = suffix.as_ref().map(|(button, _)| button.rect);
        if let Some(reset) = reset.filter(|_| bind) {
            let after = anchor.map_or_else(|| layout.label_rect.x
                + ctx.paint.measure_text(label, ctx.theme.metrics.typography.body, None).width.ceil().min(layout.label_rect.width)
                + ctx.theme.metrics.spacing.xs, |pen| pen.max_x());
            let row_label = Rect { width: layout.readout_rect.x - layout.label_rect.x, ..layout.label_rect };
            paint_reset_dot(ctx, row_label, after, reset, hash_key(("tool-setting-reset", &id)), enabled);
        }
        if let Some((button, details)) = suffix {
            let key = hash_key(("tool-setting-inputs", &id));
            let state = ctx.interaction_for_part(&PanelPartKey::Local(key), None);
            ctx.with_inventory(|paint, theme, record| button.paint(paint, theme, state, record));
            if let SliderId::ToolSetting(setting) = &id {
                let author = format!("tool-setting-inputs-{setting}");
                super::bind_panel_button(ctx, button.rect, key, None, &details.pen_tooltip, super::PanelButtonOptions {
                    author_id: Some(&author), has_popup: true, enabled, ..Default::default()
                });
            }
        }
        if !enabled || !bind { return None; }
        let accessible = if matches!(style, ToolNumberStyle::Inline | ToolNumberStyle::Toolbar { .. }) { layout.hit_rect } else { track };
        let slider_part = layout.track_rect.map(|_| {
            let surface = if matches!(row.mode, NumberRowMode::Slider { .. }) { super::SliderSurface::Track } else { super::SliderSurface::Scrub };
            (PanelPart::Slider {
                id: id.clone(), tx: thumb, track_offset: track.translate(-layout.hit_rect.x, -layout.hit_rect.y), vertical, surface, numeric: numeric.clone(), value,
            }, accessible)
        });
        ctx.mount_numeric_row(id.clone(), slider_part, numeric, value, layout, editor);
        if layout.track_rect.is_some() {
            ctx.parts.declare_tip(&PanelPartKey::Slider(id.clone()), tooltip);
        }
        if !layout.label_rect.is_empty() {
            ctx.push_part_cursor(layout.label_rect, CursorIcon::Default, PanelPart::NumericLabel { id: id.clone(), numeric: numeric.clone() });
            ctx.parts.declare_tip(&PanelPartKey::NumericLabel(id.clone()), tooltip);
        }
        if let Some(dial) = layout.dial_rect {
            ctx.push_part_cursor(dial, CursorIcon::Default, PanelPart::NumericDial { id, numeric: numeric.clone(), value });
        }
        anchor
    }
}

#[cfg(test)]
mod tests {
    use crate::tests::OutcomeActions;
    use std::sync::Arc;

    use ctk::text_edit::{KEYSYM_ESCAPE, KEYSYM_RETURN};
    use ctk::{ImeEvent, KeyModifiers, KeyPress, MouseButton, PointerEvent, PointerPhase};
    use layer_ui::{
        ColorPickerAction, CommandId, Localizer, Platform, ToolOption, UiAction, UiChange,
        UiLanguage, UiSession, UiSnapshot, regions,
    };

    use super::*;
    use crate::a11y::DRAWING_CANVAS_NODE_ID;
    use crate::host::WorkspaceHost;

    #[derive(Default)]
    struct TestRenderer;
    impl layer_render::CanvasRenderer for TestRenderer {
        type Error = std::io::Error;
        fn wet_status(&mut self) -> layer_render::WetStatus { Default::default() }
        fn end_wash(&mut self, _: layer_core::SourceTarget, _: layer_core::raster::RasterIdentity) {}
        fn set_display_rate(&mut self, _: u32) {}
        fn resize_surface(&mut self, _: u32, _: u32) -> Result<(), Self::Error> { Ok(()) }
        fn prepare_asset(&mut self, _: &layer_core::AssetId, _: layer_render::HostImage<'_>) -> Result<(), Self::Error> { Ok(()) }
        fn release_asset(&mut self, _: &layer_core::AssetId) {}
        fn submit(&mut self, _: layer_render::FramePacket<'_>) -> Result<(), Self::Error> { Ok(()) }
    }

    fn session() -> UiSession<TestRenderer> {
        let mut session = UiSession::blank_localized(TestRenderer, [1440, 900], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap();
        let layout = layer_ui::WorkspacePreset::initial(Platform::Gtk, false).layout(Platform::Gtk);
        let capture = layer_ui::WorkspaceCapture::from_template(&layout).unwrap();
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        let _ = session.finish_workspace_startup();
        session.set_host_attention(true);
        session
    }

    fn snapshot_of(s: &UiSession<TestRenderer>) -> UiSnapshot {
        UiSnapshot::from_state(s.state(), UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() }, 0)
    }

    fn build_host() -> (UiSession<TestRenderer>, WorkspaceHost) {
        let s = session();
        let mut host = WorkspaceHost::with_platform(Platform::Gtk);
        host.set_accessibility_active(true);
        host.update_snapshot(Arc::new(snapshot_of(&s)), 1);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 1);
        (s, host)
    }

    fn find_readout_rect(host: &WorkspaceHost, id: &'static str) -> Rect {
        host.latest_layout().hits
            .iter()
            .find_map(|(r, h)| {
                host.latest_layout().parts
                    .with_panel(*h, |p, part| {
                        (p == Panel::ToolSettings
                            && matches!(part, PanelPart::NumericReadout { id: SliderId::ToolSetting(name), .. } if *name == id))
                            .then_some(*r)
                    })
                    .flatten()
            })
            .expect("tool setting numeric readout hit")
    }

    fn click_center(host: &mut WorkspaceHost, rect: Rect, t: u64) -> crate::host::UiEventOutcome {
        let pos = [rect.x + rect.width * 0.5, rect.y + rect.height * 0.5];
        let _ = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 900.0], t));
        host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [1440.0, 900.0], t + 1))
    }

    fn key_press(keysym: u32, utf8: &str) -> KeyPress {
        KeyPress { keysym, utf8: utf8.to_owned(), modifiers: KeyModifiers::default() }
    }

    #[test]
    fn every_declared_tool_panel_row_is_painted_and_dispatches_its_action() {
        let (mut s, mut host) = build_host();
        let mut snapshot = Arc::new(snapshot_of(&s));
        let size = [1440.0, 2400.0];
        for (step, command) in [CommandId::Pen, CommandId::Clone, CommandId::Heal, CommandId::Eyedropper, CommandId::PolygonSelect,
            CommandId::TonalSelect, CommandId::Fill, CommandId::Crop, CommandId::Move, CommandId::Gradient].into_iter().enumerate() {
            let revision = 10 + step as u64 * 4;
            let change = s.dispatch(UiAction::Invoke { command }).unwrap();
            snapshot = Arc::new(snapshot.publish_session(&mut s, change, revision));
            host.update_snapshot(snapshot.clone(), revision);
            host.build_scene(size, 1.0, Some(true), revision);
            let view = &snapshot.tool_panel;
            assert!(!view.rows.is_empty(), "{command:?}");
            let parts: Vec<(Rect, PanelPart)> = host.latest_layout().hits.iter().filter_map(|(r, hit)| host.latest_layout().parts
                .with_panel(*hit, |p, part| (p == Panel::ToolSettings).then(|| (*r, part.clone()))).flatten()).collect();
            let bound = |action: &UiAction| parts.iter().find(|(_, part)| part.button_action() == Some(action)).map(|(r, _)| *r);
            let menu = |action: &UiAction| parts.iter().any(|(_, part)| matches!(part, PanelPart::Menu { model, .. }
                if model.sections.iter().flatten().any(|item| item.action.as_ref() == Some(action))));
            let number = |id: &str| parts.iter().any(|(_, part)| matches!(part, PanelPart::NumericReadout { id: SliderId::ToolSetting(n), .. } if *n == id));
            let mut clicks = Vec::new();
            for row in &view.rows {
                use layer_ui::ToolPanelRow as R;
                let mut commands = |items: &[layer_ui::ToolPanelCommand]| for item in items.iter().filter(|i| i.visible && i.enabled) {
                    clicks.push(bound(&item.action).unwrap_or_else(|| panic!("{command:?}: {:?} is not painted", item.command)));
                };
                match row {
                    R::Modes { items, .. } | R::Segmented { items, .. } | R::Buttons { items, .. } => commands(items),
                    R::Check(item) | R::Button(item) => commands(std::slice::from_ref(item)),
                    R::Dropdown { items, .. } => assert!(items.iter().all(|i| menu(&i.action)), "{command:?}: {row:?}"),
                    R::Sampler { source, size } => assert!(source.iter().chain([size]).flat_map(|c| &c.items).all(|i| menu(&i.action)), "{command:?}"),
                    R::SelectMenu { .. } => assert!(parts.iter().any(|(_, part)| matches!(part, PanelPart::Menu { model, .. }
                        if Some(&**model) == snapshot.application_menu(layer_ui::ApplicationMenu::Select))), "{command:?}: Select menu"),
                    R::Number(n) => assert!(number(n.setting.id), "{command:?}: {}", n.setting.id),
                    R::Range { bounds, .. } => assert!(bounds.iter().all(|n| number(n.setting.id)), "{command:?}: range"),
                    R::Grid { numbers, .. } => assert!(numbers.iter().all(|n| number(n.setting.id)), "{command:?}: grid"),
                    R::Option(ToolOption::Choice { items, segmented, .. }, _) => assert!(items.iter().filter(|i| i.enabled).all(|i|
                        if *segmented { bound(&i.action).is_some() } else { menu(&i.action) }), "{command:?}: {row:?}"),
                    R::Option(..) | R::Heading { .. } => {}
                }
            }
            if let Some(rect) = clicks.first() {
                let action = parts.iter().find(|(r, _)| r == rect).and_then(|(_, part)| part.button_action().cloned()).unwrap();
                assert!(matches!(&action, UiAction::ToolbarEdit { context, .. } if *context == view.context), "{command:?}: {action:?}");
                assert!(click_center(&mut host, *rect, revision * 10).ui_actions().eq([&action]), "{command:?}: {action:?}");
            }
        }
    }

    #[test]
    fn a_changed_setting_paints_a_reset_dot_that_size_and_strength_never_get() {
        let (mut s, mut host) = build_host();
        let mut snapshot = Arc::new(snapshot_of(&s));
        for (revision, action) in [UiAction::Invoke { command: CommandId::Pen },
            UiAction::SetToolSetting { id: "hardness".into(), value: 0.2 },
            UiAction::SetToolSetting { id: "size".into(), value: 40. },
            UiAction::SetToolSetting { id: "flow".into(), value: 0.3 }].into_iter().enumerate() {
            let change = s.dispatch(action).unwrap();
            snapshot = Arc::new(snapshot.publish_session(&mut s, change, 10 + revision as u64));
        }
        host.update_snapshot(snapshot.clone(), 20);
        host.build_scene([1440.0, 2400.0], 1.0, Some(true), 20);
        let resets: Vec<_> = snapshot.tool_panel.numbers().filter_map(|n| n.reset.as_ref().map(|reset| (n.setting.id, reset))).collect();
        assert_eq!(resets.iter().map(|(id, _)| *id).collect::<Vec<_>>(), ["hardness"]);
        let reset = &resets[0].1.action;
        let dot = host.latest_layout().hits.iter().find_map(|(r, hit)| host.latest_layout().parts
            .with_panel(*hit, |p, part| (p == Panel::ToolSettings && part.button_action() == Some(reset)).then_some(*r)).flatten())
            .expect("the changed dot is painted as a button");
        assert!(dot.width <= 24.0 && dot.height <= 24.0, "{dot:?}");
        assert!(click_center(&mut host, dot, 300).ui_actions().eq([reset]));
    }

    #[test]
    fn default_brush_panel_shows_its_key_settings_and_opens_the_brush_editor() {
        let (mut session, mut host) = build_host();
        let original = snapshot_of(&session);
        let change = session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
        let next = original.publish_session(&mut session, change, 2);
        assert_eq!(next.brush.tool_panel_settings().map(|s| s.id).collect::<Vec<_>>(),
            session.state().tool_panel_settings().map(|s| s.id).collect::<Vec<_>>());
        assert!(next.brush.tool_panel_settings().count() < next.brush.tool_settings.len());
        let edit = next.tool_panel.edit(UiAction::Invoke { command: CommandId::EditBrush });
        host.update_snapshot(Arc::new(next), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 2);
        let rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| (p == Panel::ToolSettings
                && part.button_action() == Some(&edit)).then_some(*r)).flatten()
        }).expect("Edit Brush must be reachable without scrolling past advanced settings");
        assert!(session.state().brush_settings.is_none());
        let opened = click_center(&mut host, rect, 3);
        assert!(opened.ui_actions().eq([&edit]));
        for action in opened.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert!(session.state().brush_settings.is_some());
    }

    #[test]
    fn default_brush_panel_keeps_edit_brush_reachable_on_1400x900_paintbrush() {
        let (mut session, mut host) = build_host();
        let snap = snapshot_of(&session);
        let edit = snap.tool_panel.edit(UiAction::Invoke { command: CommandId::EditBrush });
        host.update_snapshot(Arc::new(snap), 1);
        host.build_scene([1400.0, 900.0], 1.0, Some(true), 1);
        let rect = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| (p == Panel::ToolSettings
                && part.button_action() == Some(&edit)).then_some(*r)).flatten()
        }).expect("Edit Brush must remain visible and reachable without scrolling at 1400x900 on default Paintbrush");
        let opened = click_center(&mut host, rect, 2);
        assert!(opened.ui_actions().eq([&edit]));
        for action in opened.into_ui_actions() { session.dispatch(action).unwrap(); }
        assert!(session.state().brush_settings.is_some());
    }

    #[test]
    fn mounted_picker_dropdown_activates_real_sample_size_and_calibration_omits_source() {
        let (mut session, mut host) = build_host();
        session.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&session)), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 2);
        let menus = |host: &WorkspaceHost| host.latest_layout().hits.iter().filter_map(|(_, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| {
                if p == Panel::ToolSettings && let PanelPart::Menu { model, node, .. } = part {
                    Some((*node, model.clone()))
                } else { None }
            }).flatten()
        }).collect::<Vec<_>>();
        let picker = menus(&host);
        assert_eq!(picker.len(), 2);
        let (node, size) = picker.iter().find(|(_, m)| matches!(&m.sections[0][0].action,
            Some(UiAction::ToolbarEdit { action, .. }) if matches!(**action, UiAction::SetColorSampleSize { .. }))).unwrap();
        assert_eq!(size.sections[0].len(), session.state().color_picker.sample_sizes.len());
        let tree = host.build_accessibility_tree();
        for (id, model) in &picker {
            let button = &tree.nodes.iter().find(|(n, _)| n == id).unwrap().1;
            assert_eq!(button.label(), Some(model.title.as_str()));
            assert_eq!(button.has_popup(), Some(accesskit::HasPopup::Menu));
        }
        let click = |node| accesskit::ActionRequest { action: accesskit::Action::Click,
            target_tree: accesskit::TreeId::ROOT, target_node: node, data: None };
        assert!(host.apply_accessibility_action(click(*node), 3).consumed);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 4);
        let other = size.sections[0].iter().find(|i| i.selected == Some(false)).unwrap();
        let item = host.build_accessibility_tree().nodes.into_iter()
            .find(|(_, n)| n.label() == Some(other.label.as_str()) && n.supports_action(accesskit::Action::Click)).unwrap().0;
        let selected = host.apply_accessibility_action(click(item), 5);
        assert!(selected.ui_actions().eq([other.action.as_ref().unwrap()]));
        for a in selected.into_ui_actions() { session.dispatch(a).unwrap(); }
        let context = session.state().toolbar_context();
        assert_eq!(other.action, Some(UiAction::ToolbarEdit { context, action: Box::new(UiAction::SetColorSampleSize { width: session.state().color_picker.sample_width }) }));

        session.dispatch(UiAction::Effect { action: layer_ui::EffectAction::Insert { effect: "white_balance".into() } }).unwrap();
        session.frame(1, 1).unwrap();
        let calibrate = session.state().layer_properties.actions.iter().find(|a| matches!(
            a.action, layer_ui::EffectAction::Calibrate { .. })).unwrap().action.clone();
        session.dispatch(UiAction::Effect { action: calibrate }).unwrap();
        assert!(session.state().color_picker.calibrating);
        host.update_snapshot(Arc::new(snapshot_of(&session)), 6);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 6);
        let calibration = menus(&host);
        assert_eq!(calibration.len(), 1);
        assert!(matches!(&calibration[0].1.sections[0][0].action, Some(UiAction::ToolbarEdit { action, .. }) if matches!(**action, UiAction::SetColorSampleSize { .. })));

        let node = calibration[0].0;
        host.record_submitted_scene(1);
        host.ack_scene_presented(1);
        let capture = layer_ui::WorkspaceCapture::from_template(&session.state().workspace.layout).unwrap();
        let previous = session.state().toolbar_context_generation;
        session.adopt_workspace(layer_ui::PreparedWorkspace::new(capture).unwrap()).unwrap();
        assert_ne!(previous, session.state().toolbar_context_generation);
        host.update_snapshot(Arc::new(snapshot_of(&session)), 7);
        let focus = host.focused_a11y_node();
        let stale = host.apply_accessibility_action(click(node), 8);
        assert_eq!(host.focused_a11y_node(), focus);
        assert!(!stale.consumed && !stale.popup_changed && host.active_menu_popup().is_none(), "presented menu cannot reopen in the replacement workspace");
    }

    #[test]
    fn mounted_tool_choice_pointer_and_accessibility_use_the_same_live_action() {
        let (mut s, mut host) = build_host();
        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&s)), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 3);
        let tree = host.build_accessibility_tree();
        let (rect, node, action) = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            host.latest_layout().parts.with_panel(*hit, |panel, part| {
                let PanelPart::Action { key, action } = part else { return None };
                if panel != Panel::ToolSettings { return None; }
                let node = crate::panel_ctx::panel_button_base_node(panel, &PanelPartKey::Action(*key))?;
                let a11y = tree.nodes.iter().find(|(n, _)| *n == node)?.1.clone();
                (a11y.toggled() == Some(ctk::a11y::toggled(true))).then_some((*rect, node, action.clone()))
            }).flatten()
        }).expect("mounted tool settings segmented choice");
        let a11y = &tree.nodes.iter().find(|(n, _)| *n == node).unwrap().1;
        assert_eq!(a11y.bounds(), Some(ctk::a11y::ak_rect(rect)));
        assert_eq!(a11y.role(), accesskit::Role::RadioButton);
        assert!(a11y.supports_action(accesskit::Action::Click) && a11y.supports_action(accesskit::Action::Focus));
        let at = host.apply_accessibility_action(accesskit::ActionRequest {
            action: accesskit::Action::Click, target_tree: accesskit::TreeId::ROOT, target_node: node, data: None,
        }, 10);
        assert!(at.ui_actions().eq([&action]));
        assert!(click_center(&mut host, rect, 20).ui_actions().eq([&action]));
    }

    #[test]
    fn keyboard_readout_uses_scrolled_mount_bounds_before_and_after_present() {
        use layer_ui::BrushSettingsAction;
        let (mut session, mut host) = build_host();
        let viewport = [1440.0, 900.0];
        session.dispatch(UiAction::SelectBrush { id: 1 }).unwrap();
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Open }).unwrap();
        let hidden: Vec<_> = session.state().tool_settings.iter().filter(|field|
            !session.state().tool_panel_settings().any(|visible| field.id == visible.id)).map(|f| f.id).collect();
        for id in hidden { session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::ShowInToolPanel { setting: id.into() } }).unwrap(); }
        session.dispatch(UiAction::BrushSettings { action: BrushSettingsAction::Close }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&session)), 10);
        host.build_scene(viewport, 1.0, Some(true), 10);
        let node = slider_input_node_id(Panel::ToolSettings, &SliderId::ToolSetting("size"));
        let key = crate::panel_ctx::scroll_keys::TOOL_SETTINGS;
        let offset = host.latest_layout().scroll_bindings.get(&key).unwrap().max_scroll_y.min(8.0);
        assert!(offset > 0.0);
        let caret = |host: &mut WorkspaceHost, time| {
            host.set_focused_a11y_node_keyboard(Some(node));
            assert!(host.key_event(&key_press(KEYSYM_RETURN, ""), time).consumed);
            let ime = host.ime_state();
            assert!(ime.enabled);
            assert!(host.key_event(&key_press(KEYSYM_ESCAPE, ""), time + 1).consumed);
            ime.cursor_rect.y
        };
        let y = caret(&mut host, 20);
        host.sync_scroll_offset(key, offset);
        assert_eq!(host.scroll_offset(key), offset);
        assert!((caret(&mut host, 30) - (y - offset)).abs() < 0.1);
        host.build_scene(viewport, 1.0, Some(true), 40);
        host.record_submitted_scene(7);
        host.ack_scene_presented(7);
        assert!((caret(&mut host, 50) - (y - offset)).abs() < 0.1);
    }

    #[test]
    fn numeric_readout_click_owns_focus_expression_commit_escape_ime_and_cursor_hover() {
        let (mut s, mut host) = build_host();
        let initial = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value;
        assert!((initial - 48.0).abs() > 1.0);
        host.focus_canvas(0);
        assert_eq!(host.focused_a11y_node(), Some(DRAWING_CANVAS_NODE_ID));

        let readout_r = find_readout_rect(&host, "size");
        let expected_node = slider_input_node_id(Panel::ToolSettings, &SliderId::ToolSetting("size"));

        let up = click_center(&mut host, readout_r, 100);
        assert!(up.consumed && up.ime_changed);
        assert_eq!(host.focused_a11y_node(), Some(expected_node));
        assert!(host.ime_state().enabled);
        assert!(!host.has_active_drag());
        assert!(host.control_takes_key(&key_press(0x0032, "2")));

        host.build_scene([1440.0, 900.0], 1.0, Some(true), 200);
        assert_eq!(find_readout_rect(&host, "size").width, 68.0);
        let hover = host.pointer_hover(Some([readout_r.x + 10.0, readout_r.y + 10.0]), 250);
        let _ = hover;
        assert_eq!(host.desired_cursor(), CursorIcon::Text);

        for (sym, ch) in [(0x0032, "2"), (0x0034, "4"), (0x0020, " "), (0x002a, "*"), (0x0020, " "), (0x0032, "2")] {
            let typed = host.key_event(&key_press(sym, ch), 300);
            assert!(typed.consumed && typed.ime_changed);
        }
        let commit = host.key_event(&key_press(KEYSYM_RETURN, ""), 400);
        assert!(commit.consumed && commit.ime_changed);
        assert_eq!(host.focused_a11y_node(), Some(DRAWING_CANVAS_NODE_ID));
        assert!(!host.ime_state().enabled);
        assert!(commit.ui_actions().any(|a| matches!(
            a,
            UiAction::SetToolSetting { id, value: v }
                if id == "size" && (*v - 48.0).abs() < 1e-3
        )));

        for action in commit.into_ui_actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 48.0);
        let up2 = click_center(&mut host, readout_r, 500);
        assert!(up2.consumed && host.ime_state().enabled);
        assert!(host.key_event(&key_press(0x0039, "9"), 510).consumed);
        assert!(host.key_event(&key_press(0x0039, "9"), 520).consumed);
        let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 530);
        assert!(esc.consumed && esc.ime_changed);
        assert_eq!(host.focused_a11y_node(), Some(DRAWING_CANVAS_NODE_ID));
        assert!(!host.ime_state().enabled);
        assert!(esc.ui_actions().next().is_none(), "unfinished text Escape does not write the old value");
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 48.0);

        let up3 = click_center(&mut host, readout_r, 600);
        assert!(up3.consumed && host.ime_state().enabled);
        let pre = host.ime_event(
            &ImeEvent { preedit: Some("77".to_owned()), preedit_cursor: Some((0, 2)), ..ImeEvent::default() },
            610,
        );
        assert!(pre.consumed && pre.ime_changed && host.ime_state().composing);
        let esc_pre = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 620);
        assert!(esc_pre.consumed && host.ime_state().enabled && !host.ime_state().composing);
        let ime_commit = host.ime_event(&ImeEvent { commit: Some("36".to_owned()), ..ImeEvent::default() }, 630);
        assert!(ime_commit.consumed && ime_commit.ime_changed);
        let done = host.key_event(&key_press(KEYSYM_RETURN, ""), 640);
        assert!(done.consumed && !host.ime_state().enabled);
        assert!(done.ui_actions().any(|a| matches!(
            a,
            UiAction::SetToolSetting { id, value: v }
                if id == "size" && (*v - 36.0).abs() < 1e-3
        )));
        for action in done.into_ui_actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 36.0);
    }

    #[test]
    fn numeric_scrub_keeps_contact_and_resolves_cursor_at_the_pointer_on_the_presented_frame() {
        let (mut session, mut host) = build_host();
        let viewport = [1440.0, 900.0];
        let readout = find_readout_rect(&host, "size");
        let inside = [readout.x + readout.width / 2.0, readout.y + readout.height / 2.0];
        let outside = [inside[0], readout.y - 3.0];
        host.record_submitted_scene(7);
        host.ack_scene_presented(7);
        let mouse = |phase, pos, t| PointerEvent::mouse(MouseButton::Primary, phase, pos, viewport, t);
        let origin = session.state().brush.diameter;
        host.dispatch_pointer_for_scene(mouse(PointerPhase::Down, inside, 10), 7, None);
        assert!(host.has_pointer_capture());
        assert_eq!(host.desired_cursor(), CursorIcon::NsResize);
        let moved = host.dispatch_pointer_for_scene(mouse(PointerPhase::Move, outside, 11), 7, None);
        assert!(host.has_pointer_capture() && moved.cursor_changed);
        for a in moved.into_ui_actions() { session.dispatch(a).unwrap(); }
        assert!(session.state().brush.diameter > origin);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let src = ctk::PointerSource::Mouse { button: MouseButton::Primary };
        host.presented_hover(Some((inside, src, Default::default())), 12);
        assert_eq!(host.desired_cursor(), CursorIcon::NsResize);
        host.presented_hover(Some((outside, src, Default::default())), 13);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let up = host.dispatch_pointer_for_scene(mouse(PointerPhase::Up, outside, 14), 7, None);
        assert!(up.consumed && !host.has_pointer_capture());
    }

    #[test]
    fn held_size_slider_matches_native_precision_without_changing_immediate_drag() {
        let (mut s, mut host) = build_host();
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&s)), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 2);
        let readout = find_readout_rect(&host, "size");
        let font = layer_ui_kit::CapyTheme::dark_default().metrics.typography.body;
        let style = ctk_scene::TextStyle::new(font.size).with_weight(font.weight).with_tabular_nums(true);
        let text_width = ctk::with_shared_measurer(|m| m.measure(ctk_scene::TextMeasureRequest::new("18 px", style)).width);
        assert_eq!(readout.width, (text_width + 2.0 * ctk::widget::number_field::READOUT_PAD_X).ceil());
        let track = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("size"), track_offset, .. }
                    if p == Panel::ToolSettings => Some(track_offset.translate(rect.x, rect.y)),
                _ => None,
            }).flatten()
        }).expect("painted size track");
        let pos = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        let next = [pos[0] + track.width * 0.2, pos[1]];
        let numeric = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().numeric.clone();
        let direct_fill = 0.5 + ((next[0] - track.x).floor() - (pos[0] - track.x).floor()) / track.width;
        let direct_value = numeric.resolve_position(32.0, direct_fill) as f32;
        host.pointer_hover(Some(pos), 3);
        assert_eq!(host.desired_cursor(), CursorIcon::Default);
        let mut send = |phase, point, now| {
            let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, point, [1440.0, 900.0], now));
            for action in out.into_ui_actions() { s.dispatch(action).unwrap(); }
            s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value
        };
        assert_eq!(send(PointerPhase::Down, pos, 1_000_000), 32.0);
        assert_eq!(send(PointerPhase::Move, next, 600_000_000), 48.0);
        assert_eq!(send(PointerPhase::Up, next, 610_000_000), 48.0);
        assert_eq!(send(PointerPhase::Down, pos, 700_000_000), 32.0);
        assert_eq!(send(PointerPhase::Move, next, 710_000_000), direct_value);
        assert!(direct_value > 48.0);
        let escaped = host.key_event(&key_press(ctk::text_edit::KEYSYM_ESCAPE, ""), 720_000_000);
        assert!(escaped.consumed);
        for action in escaped.into_ui_actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().brush.diameter, 48.0, "Escape restores the value before the new gesture");
    }

    #[test]
    fn wheel_over_numeric_readout_steps_value_and_a11y_readout_bounds_match_rendered_box() {
        let (s, mut host) = build_host();
        let initial = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value;
        let readout_r = find_readout_rect(&host, "size");

        let tree = host.build_accessibility_tree();
        let by_aid = |aid: &str| {
            tree.nodes.iter().find(|(_, n)| n.author_id() == Some(aid)).map(|(_, n)| n.bounds().unwrap()).unwrap()
        };
        let input_b = by_aid("tool-setting-size");
        let slider_b = by_aid("tool-setting-size-slider");
        assert!((input_b.x0 as f32 - readout_r.x).abs() < 0.5);
        assert!((input_b.y0 as f32 - readout_r.y).abs() < 0.5);
        assert!(((input_b.x1 - input_b.x0) as f32 - readout_r.width).abs() < 0.5);
        assert!(((input_b.y1 - input_b.y0) as f32 - readout_r.height).abs() < 0.5);
        assert!(slider_b.x1 <= input_b.x0, "track a11y {:?} must not overlap readout {:?}", slider_b, input_b);

        let w1 = host.scroll_event([readout_r.x + readout_r.width * 0.5, readout_r.y + readout_r.height * 0.5], [0.0, -1.0], 700);
        assert!(w1.consumed);
        let stepped1 = w1.into_ui_actions().find_map(|a| match a {
            UiAction::SetToolSetting { id, value: v } if id == "size" => Some(v),
            _ => None,
        }).expect("wheel on readout emits value");
        assert!(stepped1 > initial);

    }

    #[test]
    fn typed_brush_size_above_slider_max_in_tool_panel_and_slider_keeps_2048_end() {
        let (mut s, mut host) = build_host();
        for (text, expected, t) in [("6400", 6400.0, 100u64), ("15000", 10_000.0, 200u64)] {
            let readout = find_readout_rect(&host, "size");
            let up = click_center(&mut host, readout, t);
            assert!(up.consumed && host.ime_state().enabled);
            for (i, ch) in text.chars().enumerate() {
                let mut buf = [0u8; 4];
                let s_ch = ch.encode_utf8(&mut buf);
                assert!(host.key_event(&key_press(ch as u32, s_ch), t + 10 + i as u64).consumed);
            }
            let done = host.key_event(&key_press(KEYSYM_RETURN, ""), t + 50);
            assert!(done.consumed && !host.ime_state().enabled);
            for action in done.into_ui_actions() { s.dispatch(action).unwrap(); }
            host.update_snapshot(Arc::new(snapshot_of(&s)), t + 60);
            host.build_scene([1440.0, 900.0], 1.0, Some(true), t + 60);
            assert_eq!(s.state().brush.diameter, expected);
        }

        let track = host.latest_layout().hits.iter().find_map(|(rect, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("size"), track_offset, .. }
                    if p == Panel::ToolSettings => Some(track_offset.translate(rect.x, rect.y)),
                _ => None,
            }).flatten()
        }).unwrap();
        let y = track.y + track.height * 0.5;
        let viewport = [1440.0, 900.0];
        let drag = [
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, [track.x + track.width * 0.5, y], viewport, 300)),
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Move, [track.max_x() + 40.0, y], viewport, 310)),
            host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, [track.max_x() + 40.0, y], viewport, 320)),
        ];
        for out in drag {
            for action in out.into_ui_actions() { s.dispatch(action).unwrap(); }
        }
        assert_eq!(s.state().brush.diameter, 2048.0);
    }

    #[test]
    fn color_mixing_bar_selects_tips_and_resets_in_side_panel_and_brush_editor() {
        use crate::brush_settings::BrushItem;
        use crate::dialogs::DialogItem;
        use crate::overlays::OverlayPart;
        use layer_core::DefaultBrushPreset;
        use layer_ui::{BrushSettingsAction, BrushSettingsSection};
        use layer_ui_kit::components::form::{FormPart, FormTarget};

        let (mut s, mut host) = build_host();
        let mut rev = 10u64;
        let mut snap = Arc::new(snapshot_of(&s));
        let dispatch_sync = |s: &mut layer_ui::UiSession<_>, host: &mut WorkspaceHost, snap: &mut Arc<UiSnapshot>, rev: &mut u64, actions: Vec<UiAction>| {
            for action in actions {
                *rev += 1;
                let change = s.dispatch(action).unwrap();
                *snap = Arc::new(snap.publish_session(s, change, *rev));
            }
            host.update_snapshot(snap.clone(), *rev);
            host.build_scene([1440.0, 1200.0], 1.0, Some(true), *rev);
        };

        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, vec![UiAction::SelectBrush { id: DefaultBrushPreset::WetRound as u32 }]);

        let expected = [
            (CommandId::ColorMixPaint, "Pigment (Kubelka–Munk)"),
            (CommandId::ColorMixOklab, "Oklab"),
            (CommandId::ColorMixLinear, "Linear light"),
            (CommandId::ColorMixClassic, "Gamma-encoded RGB"),
        ];
        let mut rects = Vec::new();
        for (command, label) in expected {
            let action = snap.tool_panel.edit(UiAction::Invoke { command });
            let (rect, hit) = host.latest_layout().hits.iter().find_map(|(r, hit)| {
                host.latest_layout().parts.with_panel(*hit, |p, part| {
                    (p == Panel::ToolSettings && part.button_action() == Some(&action)).then_some((*r, *hit))
                }).flatten()
            }).unwrap_or_else(|| panic!("side panel button missing for {command:?}"));
            let tip = crate::targets::tooltip_for(&host.latest_layout().parts, Some(&snap), hit, &snap.settings.localization, false)
                .map(|t| t.text);
            assert_eq!(tip.as_deref(), Some(label), "{command:?} side panel tooltip");
            rects.push(rect);
        }
        let tree = host.build_accessibility_tree();
        for (index, (_, label)) in expected.iter().enumerate() {
            let node = tree.nodes.iter().find(|(_, n)| n.role() == accesskit::Role::RadioButton && n.label() == Some(*label))
                .map(|(_, n)| n).unwrap_or_else(|| panic!("radio node missing for {label}"));
            let want = if index == 0 { accesskit::Toggled::True } else { accesskit::Toggled::False };
            assert_eq!(node.toggled(), Some(want), "{label} initial toggled state");
        }

        let actions: Vec<_> = click_center(&mut host, rects[3], 100).into_ui_actions().collect();
        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, actions);
        let reset = snap.tool_panel.rows.iter().find_map(|row| match row {
            layer_ui::ToolPanelRow::Segmented { id: "color-mixing", reset, .. } => reset.clone(),
            _ => None,
        }).expect("changed mixing bar shows reset dot");
        assert_eq!(reset.tooltip.as_ref(), "Default: Pigment (Kubelka–Munk). Click to reset.");
        let dot = host.latest_layout().hits.iter().find_map(|(r, hit)| {
            host.latest_layout().parts.with_panel(*hit, |p, part| {
                (p == Panel::ToolSettings && part.button_action() == Some(&reset.action)).then_some(*r)
            }).flatten()
        }).expect("side panel reset dot painted");
        assert!(!dot.is_empty());

        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, vec![
            UiAction::BrushSettings { action: BrushSettingsAction::Open },
            UiAction::BrushSettings { action: BrushSettingsAction::Section { section: BrushSettingsSection::Mixing } },
        ]);
        let view = snap.brush_settings.as_deref().expect("brush settings open");
        let choice = view.choice_or_order("color_mixing").expect("color_mixing in Mixing");
        assert!(choice.note.contains("transfer curve"), "{}", choice.note);
        for (index, (_, label)) in expected.iter().enumerate() {
            let form_part = FormPart { item: DialogItem::Brush(BrushItem::Choice("color_mixing")), target: FormTarget::Option(index) };
            let hit = host.latest_layout().hits.iter().find_map(|(_, h)| {
                host.latest_layout().parts.with_overlay(*h, |part| matches!(part, OverlayPart::Form(p) if *p == form_part)).filter(|&ok| ok).map(|_| *h)
            }).unwrap_or_else(|| panic!("editor option {index} painted"));
            let tip = crate::targets::tooltip_for(&host.latest_layout().parts, Some(&snap), hit, &snap.settings.localization, false)
                .map(|t| t.text);
            assert_eq!(tip.as_deref(), Some(*label));
        }

        let reset_part = FormPart { item: DialogItem::Brush(BrushItem::Choice("color_mixing")), target: FormTarget::Reset };
        let editor_reset = host.latest_layout().hits.iter().find_map(|(r, h)| {
            host.latest_layout().parts.with_overlay(*h, |part| matches!(part, OverlayPart::Form(p) if *p == reset_part)).filter(|&ok| ok).map(|_| *r)
        }).expect("editor reset dot painted");
        let pos = [editor_reset.x + editor_reset.width * 0.5, editor_reset.y + editor_reset.height * 0.5];
        let mut actions: Vec<_> = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Down, pos, [1440.0, 1200.0], 200))
            .into_ui_actions().collect();
        actions.extend(host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, PointerPhase::Up, pos, [1440.0, 1200.0], 201))
            .into_ui_actions());
        assert!(actions.iter().any(|a| matches!(a, UiAction::ToolbarEdit { action, .. } if matches!(**action, UiAction::ResetToolSetting { ref id } if id == "color_mixing"))), "{actions:?}");
        dispatch_sync(&mut s, &mut host, &mut snap, &mut rev, actions);
        let view = snap.brush_settings.as_deref().unwrap();
        let choice = view.choice_or_order("color_mixing").unwrap();
        assert!(!choice.changed);
        assert!(choice.note.contains("real pigment"), "{}", choice.note);
        assert!(snap.tool_panel.rows.iter().any(|row| matches!(row,
            layer_ui::ToolPanelRow::Segmented { id: "color-mixing", reset: None, items, .. } if items[0].selected)));
    }
}
