use ctk::{
    Checkbox, Flex, ImeCursorState, Interaction, Main,
    PointerPhase, ScrollAreaKey, ScrollView, SegmentedItem, SliderGroup, Span,
    Update, hash_key, place,
};
use ctk_scene::{CursorIcon, Radii, Rect, Size, TextAlign};
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{
    CommandState, NumericKind, Panel, PanelScrollMeasurement, ToolActionRow, ToolSetItem,
    ToolSetting, UiAction,
};
use layer_ui_kit::components::controls::{
    TextRole, ToolSettingsRow, beside_row_rects, build_tool_settings_rows, labeled_segmented_rects,
    paint_choice_grid,
    paint_color_picker_sections, paint_segmented_entries, paint_tool_action_row,
};
use layer_ui_kit::components::number_row::{
    NumberRow, NumberRowMode,
};
use layer_ui_kit::metrics::tool_settings::*;
use layer_ui_kit::CapyCheckbox;

use crate::SliderId;
use crate::a11y::{slider_input_node_id, slider_node_id};
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, AppSliderGroup, NumericPanelControls, PanelDeps, PanelEvent, PanelMeasureContext,
    PanelModule, PanelPart, PanelPartKey,
    dispatch_standard_panel_event, paint_context_menu_button, tool_choice_menu, menu_choice,
};

const POLICY_SCROLL_OVERSCAN: f32 = 80.0;

pub struct ToolSettingsPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
    controls: NumericPanelControls,
}

impl ToolSettingsPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting(_))).with_hold_precision(),
            scroll: ScrollView::new(scroll_key),
            controls: NumericPanelControls::new(Panel::ToolSettings),
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.controls.revision }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.controls.state.has_active_drag() }
    pub(crate) fn is_editing(&self) -> bool { self.controls.state.is_editing() }
    pub(crate) fn has_ime_preedit(&self) -> bool { self.controls.state.has_ime_preedit() }
    pub(crate) fn ime_state(&mut self) -> Option<ImeCursorState> { self.controls.state.ime_state() }

}

impl PanelModule for ToolSettingsPanel {
    fn panel(&self) -> Panel { Panel::ToolSettings }
    fn deps(&self) -> PanelDeps { crate::panels::panel_deps(Panel::ToolSettings) }

    fn measure(&self, ctx: &PanelMeasureContext<'_>) -> (f32, Option<PanelScrollMeasurement>) {
        if ctx.snapshot.document.layer_tools.tool.picks_color() {
            let rows = if ctx.snapshot.brush.color_picker.calibrating { 1.0 } else { 2.0 };
            let h = ctx.metrics.spacing.panel_inset * 2.0 + rows * MEASURE_ROW_HEIGHT;
            return (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }));
        }
        let count = ctx.snapshot.brush.tool_settings.len()
            + ctx.snapshot.brush.tool_extra.len()
            + ctx.snapshot.brush.tool_actions.len().min(4);
        let h = ctx.metrics.spacing.panel_inset * 2.0 + count as f32 * MEASURE_ROW_HEIGHT;
        (h, Some(PanelScrollMeasurement { fixed_height: 0.0, unit_height: 0.0 }))
    }

    fn paint(&self, ctx: &mut PanelContentContext<'_>, body: Rect) {
        self.controls.scope(ctx);
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let m = ctx.theme.metrics;
        let viewport = place(
            body, Span::inset(PAD, MIN_VIEWPORT_WIDTH), Span::inset(PAD, MIN_VIEWPORT_HEIGHT),
        );
        if ctx.snapshot.document.layer_tools.tool.picks_color() {
            let picker = &ctx.snapshot.brush.color_picker;
            let source_states = [
                ctx.action_state(hash_key((80u8, 0u8)), true),
                ctx.action_state(hash_key((80u8, 1u8)), picker.can_sample_layer),
            ];
            let size_states: Vec<_> = picker.sample_sizes.iter().enumerate()
                .map(|(i, _)| ctx.action_state(hash_key((81u8, i)), true)).collect();
            let (texts, hits) = paint_color_picker_sections(
                &mut ctx.paint,
                ctx.theme,
                viewport,
                &ctx.snapshot.brush.color_picker,
                &ctx.snapshot.settings.localization,
                source_states, &size_states,
            );
            for (r, t) in texts { ctx.record(ElementKind::TextRun, r, Some(t.as_str())); }
            for hit in hits { ctx.push_action_hit(hit.rect, hit.key, hit.action); }
            return;
        }
        let rows = build_tool_settings_rows(
            &ctx.snapshot.brush.tool_settings,
            &ctx.snapshot.brush.tool_extra,
            &ctx.snapshot.brush.tool_actions,
            &ctx.snapshot.commands,
            &ctx.snapshot.settings.localization,
        );
        let row_gap = m.spacing.sm;
        let column = rows.iter().fold(Flex::column().gap(row_gap), |f, row| {
            f.slot(Main::Fixed(row.height(viewport.width, row_gap)), Span::FILL)
        });
        let content_h = if rows.is_empty() { 0.0 }
            else { column.arrange(Size::new(viewport.width, f32::INFINITY)).2 + row_gap };
        let brush_changed = ctx.snapshot.brush.tool_set.subtools.iter().any(|i| i.selected && i.changed)
            || ctx.snapshot.brush.tool_panels.tools.subtools.iter().any(|i| i.selected && i.changed);

        ctx.with_scroll(viewport, content_h, |ctx, scope| {
            let y0 = scope.offset_y - POLICY_SCROLL_OVERSCAN;
            let column = column.window(y0, scope.offset_y + viewport.height + POLICY_SCROLL_OVERSCAN);
            for (idx, r) in column.place(viewport) {
                self.paint_row(ctx, idx, &rows[idx], r, row_gap, brush_changed);
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(upd) = self.controls.pointer(&mut self.sliders, event, part, hit_rect, ctx) { return upd; }
                let mut combined = if event.phase == PointerPhase::Down {
                    self.controls.blur(&mut self.sliders, || ctx.alloc_action_seq())
                } else { Update::ignored() };
                combined.merge(dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders),
                    PanelEvent::Pointer { event, part, hit_rect, ctx }));
                if event.phase == PointerPhase::Down && combined.consumed
                    && let Some(PanelPart::Slider { id, .. }) = part
                { combined.push_focus(self.controls.slider_node(id)); }
                combined
            }
            PanelEvent::Scroll { delta, modifiers, part } => self.controls.wheel(&mut self.sliders, delta, modifiers, part)
                .unwrap_or_else(|| dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Scroll { delta, modifiers, part })),
            PanelEvent::Key { key, focused, ctx } => self.controls.key(&mut self.sliders, key, focused, ctx),
            PanelEvent::Ime(ime) => self.controls.ime(&mut self.sliders, ime),
            PanelEvent::FocusLost(node) => self.controls.focus_lost(&mut self.sliders, node),
            PanelEvent::Cancel => {
                let mut out = self.controls.cancel(&mut self.sliders);
                out.merge(dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Cancel));
                out
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), other),
        }
    }

}

impl ToolSettingsPanel {
    fn paint_row(
        &self,
        ctx: &mut PanelContentContext<'_>,
        idx: usize,
        row: &ToolSettingsRow<'_>,
        r: Rect,
        row_gap: f32,
        brush_changed: bool,
    ) {
        let m = ctx.theme.metrics;
        match row {
            ToolSettingsRow::Heading(title) => {
                let tr = place(r, Span::FILL, Span::start(HEADING_TOP_OFFSET, m.typography.sm.line_height));
                ctx.text(tr, title, TextRole::SectionHeading, TextAlign::Start);
            }
            ToolSettingsRow::Setting(s) => self.paint_setting_row(ctx, s, r),
            ToolSettingsRow::Range { label, bounds } => self.controls.paint_range(ctx, label, *bounds, r, false),
            ToolSettingsRow::Beside { choice_items, columns, settings } => {
                let (grid_r, setting_rects) = beside_row_rects(
                    r, (*columns).max(1) as usize, choice_items.len(), settings.len(), row_gap, m.spacing.lg,
                );
                paint_choice_grid_row(ctx, grid_r, idx, (*columns).max(1) as usize, choice_items);
                for (s, sr) in settings.iter().zip(setting_rects) {
                    self.paint_setting_row(ctx, s, sr);
                }
            }
            ToolSettingsRow::Choice { label, labeled: true, segmented: true, items, .. } => {
                let (lr, seg_r) = labeled_segmented_rects(r, items.len(), &m);
                ctx.text(lr, label, TextRole::Body, TextAlign::Start);
                paint_segmented_choices(ctx, seg_r, idx, items);
            }
            ToolSettingsRow::Choice { label, segmented: true, items, .. } => {
                let seg_r = paint_titled_slot(ctx, r, label, CHOICE_SEG_HEIGHT);
                paint_segmented_choices(ctx, seg_r, idx, items);
            }
            ToolSettingsRow::Choice { label, columns: Some(cols), items, .. } => {
                let grid_r = paint_titled_slot(ctx, r, label, (r.height - m.typography.label.line_height).max(SEG_BTN_SIZE));
                paint_choice_grid_row(ctx, grid_r, idx, (*cols).max(1) as usize, items);
            }
            ToolSettingsRow::Choice { label, items, .. } => {
                let btn_r = paint_titled_slot(ctx, r, label, SEG_BTN_SIZE);
                let sel = items.iter().find(|i| i.selected).or_else(|| items.first());
                let key = hash_key((5u8, idx));
                let model = tool_choice_menu(label, items);
                paint_context_menu_button(ctx, btn_r, sel.filter(|i| !i.icon.is_empty()).map(|i| i.icon),
                    sel.map_or("", |i| i.label.as_ref()), key, model);
            }
            ToolSettingsRow::CheckItem(item) => paint_checkbox(
                ctx, r, hash_key((1u8, idx)), item.selected, item.label.as_ref(), item.enabled, item.action.clone(),
            ),
            ToolSettingsRow::Gradient(control) => {
                let bar_r = paint_titled_slot(ctx, r, control.label.as_str(), m.typography.header.line_height);
                ctx.record(ElementKind::CustomDrawing, bar_r, None);
                let def_grad = GradientDefinition::default();
                let grad = match &control.value { EffectValue::Gradient(g) => g, _ => &def_grad };
                ctx.gradient_bar(bar_r, Radii::uniform(m.radius.control), grad, None);
            }
            ToolSettingsRow::Action { state, checkable: true } => paint_checkbox(
                ctx, r, hash_key((2u8, idx)), state.selected, state.label.as_ref(),
                state.enabled, UiAction::Invoke { command: state.id },
            ),
            ToolSettingsRow::Action { state, checkable: false } => {
                let key = hash_key((3u8, idx));
                let st = ctx.action_state(key, state.enabled).with(Interaction::SELECTED, state.selected);
                ctx.control_button(r, state.label.as_ref(), true, st);
                if state.enabled { ctx.push_action_hit(r, key, UiAction::Invoke { command: state.id }); }
            }
            ToolSettingsRow::CommandGroup { label, segmented: true, commands } => {
                let seg_r = paint_titled_slot(ctx, r, label, SEG_BTN_SIZE);
                paint_command_segmented(ctx, seg_r, idx, commands);
            }
            ToolSettingsRow::CommandGroup { label, segmented: false, commands } => {
                let btn_r = paint_titled_slot(ctx, r, label, SEG_BTN_SIZE);
                let sel = commands.iter().find(|c| c.selected).or_else(|| commands.first());
                let key = hash_key((6u8, idx));
                let model = commands.iter().any(|c| c.enabled).then(|| layer_ui::ContextMenu {
                    title: label.to_string(),
                    sections: vec![commands.iter().map(|c| {
                        let mut item = menu_choice(c.label.as_ref(), UiAction::Invoke { command: c.id }, c.selected);
                        item.enabled = c.enabled;
                        item.icon = c.icon.map(Into::into);
                        item
                    }).collect()],
                });
                paint_context_menu_button(ctx, btn_r, sel.and_then(|c| c.icon),
                    sel.map_or("", |c| c.label.as_ref()), key, model);
            }
            ToolSettingsRow::ActionRow { row_kind, commands } => {
                paint_action_row(ctx, r, idx, *row_kind, commands, brush_changed);
            }
        }
    }

    fn paint_setting_row(&self, ctx: &mut PanelContentContext<'_>, s: &ToolSetting, rect: Rect) {
        let id = SliderId::ToolSetting(s.id);
        let value = ctx.slider_value(&id, s.value);
        let (fill, readout) = resolve_slider_fill_and_text(&s.numeric, value);
        let node = ctx.scoped_node(slider_node_id(ctx.panel, &id));
        let readout_node = ctx.scoped_node(slider_input_node_id(ctx.panel, &id));
        let readout_part = PanelPart::NumericReadout { id: id.clone(), numeric: s.numeric.clone(), value };
        let editing_geom = self.controls.state.editing_geometry(&id);
        let editing = editing_geom.is_some();
        let focus_dial = !editing && s.numeric.kind == NumericKind::Dial
            && self.controls.state.focused_control() == Some(&id);
        let row_state = if s.numeric.kind == NumericKind::Dial {
            ctx.interaction_for_part(&PanelPartKey::NumericDial(id.clone()), Some(readout_node))
        } else {
            ctx.interaction_for_part(&PanelPartKey::Slider(id.clone()), Some(node))
        };
        let readout_state = ctx.interaction_for(&readout_part, Some(readout_node));
        let readout_state = readout_state.with(Interaction::FOCUS_VISIBLE, !focus_dial && readout_state.is_focus_visible());
        let pre = NumberRow::layout(
            rect, ctx.theme, s.numeric.kind == NumericKind::Slider, s.numeric.kind == NumericKind::Dial,
        );
        let thumb_track = pre.track_rect.unwrap_or(rect);
        let thumb_tx = ctx.slider_thumb(&id, thumb_track, false, fill);
        let mode = match s.numeric.kind {
            NumericKind::Slider => NumberRowMode::Slider { fill, thumb_transform: thumb_tx },
            NumericKind::Dial => NumberRowMode::Dial { degrees: f64::from(value) * s.numeric.scale },
            NumericKind::Number => NumberRowMode::Number,
        };
        let layout = NumberRow {
            rect, label: s.label.as_ref(), readout: readout.as_str(), mode, row_state, readout_state,
            editor: editing_geom.as_ref().map(|(g, _)| g),
            invalid: editing_geom.as_ref().is_some_and(|(_, inv)| *inv),
        }
        .paint(&mut ctx.paint, ctx.theme);

        ctx.record(ElementKind::Slider, rect, Some(s.label.as_ref()));
        ctx.record(ElementKind::TextRun, layout.label_rect, Some(s.label.as_ref()));
        ctx.record(ElementKind::TextRun, layout.readout_rect, Some(readout.as_str()));

        let track_hit = layout.track_rect.map_or(rect, |tr| {
            let top = tr.y - ctx.theme.metrics.spacing.md;
            Rect::new(rect.x, top, (layout.readout_rect.x - rect.x).max(tr.width), rect.max_y() - top)
        });
        ctx.bind_slider(
            id.clone(), thumb_tx, thumb_track, false, Some(track_hit), Some(layout.readout_rect), &s.numeric, value,
        );
        ctx.push_part_cursor(
            layout.label_rect, CursorIcon::Default,
            PanelPart::NumericLabel { id: id.clone(), numeric: s.numeric.clone() },
        );
        ctx.bind_numeric_readout(readout_node, readout_part, layout.readout_rect, editing);
        if let Some(dial_r) = layout.dial_rect {
            ctx.push_part_cursor(
                dial_r, CursorIcon::Pointer,
                PanelPart::NumericDial { id, numeric: s.numeric.clone(), value },
            );
        }
    }


}

fn paint_titled_slot(ctx: &mut PanelContentContext<'_>, r: Rect, label: &str, h: f32) -> Rect {
    if label.is_empty() { return r; }
    let m = ctx.theme.metrics;
    let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
    ctx.text(lr, label, TextRole::CaptionSecondary, TextAlign::Start);
    Rect::new(r.x, r.y + m.typography.label.line_height, r.width, h)
}

fn paint_checkbox(
    ctx: &mut PanelContentContext<'_>, r: Rect, key: u64, checked: bool, label: &str,
    enabled: bool, action: UiAction,
) {
    let state = ctx.action_state(key, enabled);
    Checkbox { class: CapyCheckbox::Standard, rect: r, checked, label: Some(label), state }
        .paint(&mut ctx.paint, ctx.theme);
    ctx.record(ElementKind::Toggle, r, Some(label));
    ctx.record(ElementKind::TextRun, r, Some(label));
    if enabled { ctx.push_action_hit(r, key, action); }
}

fn paint_segmented_choices(ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, items: &[ToolSetItem]) {
    ctx.record(ElementKind::Segmented, rect, None);
    let seg_items: Vec<SegmentedItem<'_>> = items.iter().enumerate().map(|(i, item)| {
        let icon = (!item.icon.is_empty()).then_some(item.icon);
        SegmentedItem {
            label: icon.is_none().then_some(item.label.as_ref()), icon, selected: item.selected,
            state: ctx.action_state(hash_key((4u8, row_idx, i)), item.enabled),
        }
    }).collect();
    for seg in paint_segmented_entries(&mut ctx.paint, ctx.theme, rect, false, &seg_items) {
        let item = &items[seg.index];
        ctx.record(ElementKind::Toggle, seg.rect, Some(item.label.as_ref()));
        if !item.icon.is_empty() { ctx.record(ElementKind::Icon, seg.rect, Some(item.icon)); }
        else { ctx.record(ElementKind::TextRun, seg.rect, Some(item.label.as_ref())); }
        if item.enabled { ctx.push_action_hit(seg.rect, hash_key((4u8, row_idx, seg.index)), item.action.clone()); }
    }
}

fn paint_command_segmented(ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, commands: &[&CommandState]) {
    ctx.record(ElementKind::Segmented, rect, None);
    let seg_items: Vec<SegmentedItem<'_>> = commands.iter().enumerate().map(|(i, cmd)| SegmentedItem {
        label: cmd.icon.is_none().then_some(cmd.label.as_ref()), icon: cmd.icon,
        selected: cmd.selected, state: ctx.action_state(hash_key((7u8, row_idx, i)), cmd.enabled),
    }).collect();
    for seg in paint_segmented_entries(&mut ctx.paint, ctx.theme, rect, false, &seg_items) {
        let cmd = commands[seg.index];
        ctx.record(ElementKind::Toggle, seg.rect, Some(cmd.label.as_ref()));
        if let Some(icon) = cmd.icon { ctx.record(ElementKind::Icon, seg.rect, Some(icon)); }
        else { ctx.record(ElementKind::TextRun, seg.rect, Some(cmd.label.as_ref())); }
        if cmd.enabled {
            ctx.push_action_hit(seg.rect, hash_key((7u8, row_idx, seg.index)), UiAction::Invoke { command: cmd.id });
        }
    }
}

fn paint_choice_grid_row(ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, cols: usize, items: &[ToolSetItem]) {
    let states: Vec<_> = items.iter().enumerate().map(|(i, item)| ctx.action_state(hash_key((8u8, row_idx, i)), item.enabled)).collect();
    for cell in paint_choice_grid(&mut ctx.paint, ctx.theme, rect, row_idx, cols, items, &states) {
        let item = &items[cell.index];
        ctx.record(ElementKind::Toggle, cell.rect, Some(item.label.as_ref()));
        if let Some(ir) = cell.icon_rect { ctx.record(ElementKind::Icon, ir, Some(item.icon)); }
        if let Some(tr) = cell.text_rect { ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref())); }
        if item.enabled { ctx.push_action_hit(cell.rect, cell.key, item.action.clone()); }
    }
}

fn paint_action_row(
    ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, row_kind: ToolActionRow,
    commands: &[&CommandState], brush_changed: bool,
) {
    let states: Vec<_> = commands.iter().enumerate().map(|(i, cmd)| ctx.action_state(hash_key((9u8, row_idx, i)), cmd.enabled)).collect();
    let painted = paint_tool_action_row(
        &mut ctx.paint, ctx.theme, rect, row_idx, row_kind, commands, brush_changed, &states,
    );
    for p in painted {
        let cmd = commands[p.index];
        ctx.record(ElementKind::Button, p.rect, Some(cmd.label.as_ref()));
        if let Some(ir) = p.icon_rect && let Some(ic) = cmd.icon { ctx.record(ElementKind::Icon, ir, Some(ic)); }
        if let Some(tr) = p.text_rect { ctx.record(ElementKind::TextRun, tr, Some(cmd.label.as_ref())); }
        if cmd.enabled { ctx.push_action_hit(p.rect, p.key, UiAction::Invoke { command: cmd.id }); }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ctk::text_edit::{KEYSYM_ESCAPE, KEYSYM_RETURN};
    use ctk::{ImeEvent, KeyModifiers, KeyPress, MouseButton, PointerEvent, PointerPhase};
    use layer_ui::{
        ColorPickerAction, CommandId, Localizer, Platform, ToolOption, UiChange,
        UiLanguage, UiSession, UiSnapshot, regions,
    };
    use layer_ui_kit::components::controls::push_tool_option_rows;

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
        host.hits()
            .iter()
            .find_map(|(r, h)| {
                host.parts()
                    .with_panel(*h, |p, part| {
                        (p == Panel::ToolSettings
                            && matches!(part, PanelPart::NumericReadout { id: SliderId::ToolSetting(name), .. } if *name == id))
                            .then_some(*r)
                    })
                    .flatten()
            })
            .expect("tool setting numeric readout hit")
    }

    fn find_slider_rect(host: &WorkspaceHost, id: &'static str) -> Rect {
        host.hits()
            .iter()
            .find_map(|(r, h)| {
                host.parts()
                    .with_panel(*h, |p, part| {
                        (p == Panel::ToolSettings
                            && matches!(part, PanelPart::Slider { id: SliderId::ToolSetting(name), .. } if *name == id))
                            .then_some(*r)
                    })
                    .flatten()
            })
            .expect("tool setting slider hit")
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
    fn checklist_renders_all_items_and_tonal_select_uses_range_and_selection_mode() {
        let make_item = |n: usize| ToolSetItem {
            enabled: true, disabled_reason: None, label: format!("Item {n}").into(), icon: "",
            action: UiAction::Invoke { command: CommandId::SelectionNew },
            tap_action: None, selected: n.is_multiple_of(2), preview: None, changed: false,
        };
        let checklist = ToolOption::Checklist {
            id: "channels", label: "Channels".into(), items: (0..6).map(make_item).collect(),
        };
        let mut rows = Vec::new();
        push_tool_option_rows(&mut rows, &checklist);
        assert_eq!(rows.len(), 6);

        let mut s = session();
        let brush_snap = snapshot_of(&s);
        let brush_rows = build_tool_settings_rows(
            &brush_snap.brush.tool_settings, &brush_snap.brush.tool_extra,
            &brush_snap.brush.tool_actions, &brush_snap.commands, &brush_snap.settings.localization,
        );
        assert!(brush_rows.iter().any(|r| matches!(
            r,
            ToolSettingsRow::ActionRow { row_kind: ToolActionRow::Brush, commands }
                if commands.iter().any(|c| c.id == CommandId::EditBrush)
        )));

        s.dispatch(UiAction::Invoke { command: CommandId::TonalSelect }).unwrap();
        let custom_action = s.state().tool_extra.iter().find_map(|opt| match opt {
            ToolOption::Choice { items, .. } => items.last().map(|item| item.action.clone()),
            _ => None,
        });
        if let Some(act) = custom_action {
            let _ = s.dispatch(act);
        }
        let tonal_snap = snapshot_of(&s);
        let tonal_rows = build_tool_settings_rows(
            &tonal_snap.brush.tool_settings, &tonal_snap.brush.tool_extra,
            &tonal_snap.brush.tool_actions, &tonal_snap.commands, &tonal_snap.settings.localization,
        );
        assert!(tonal_rows.iter().any(|r| matches!(r, ToolSettingsRow::Range { .. })));
        assert!(tonal_rows.iter().any(|r| matches!(r, ToolSettingsRow::CommandGroup { segmented: true, .. })));

        s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
        let picker_snap = snapshot_of(&s);
        assert!(picker_snap.document.layer_tools.tool.picks_color());
    }

    #[test]
    fn numeric_readout_click_owns_focus_expression_commit_escape_ime_and_cursor_hover() {
        let (mut s, mut host) = build_host();
        let initial = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value;
        assert!((initial - 48.0).abs() > 1.0);
        host.focus_canvas();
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
        assert!(commit.actions().iter().any(|a| matches!(
            a,
            UiAction::SetToolSetting { id, value: v }
                if id == "size" && (*v - 48.0).abs() < 1e-3
        )));

        for action in commit.actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 48.0);
        let up2 = click_center(&mut host, readout_r, 500);
        assert!(up2.consumed && host.ime_state().enabled);
        assert!(host.key_event(&key_press(0x0039, "9"), 510).consumed);
        assert!(host.key_event(&key_press(0x0039, "9"), 520).consumed);
        let esc = host.key_event(&key_press(KEYSYM_ESCAPE, ""), 530);
        assert!(esc.consumed && esc.ime_changed);
        assert_eq!(host.focused_a11y_node(), Some(DRAWING_CANVAS_NODE_ID));
        assert!(!host.ime_state().enabled);
        assert!(esc.actions().is_empty(), "unfinished text Escape does not write the old value");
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
        assert!(done.actions().iter().any(|a| matches!(
            a,
            UiAction::SetToolSetting { id, value: v }
                if id == "size" && (*v - 36.0).abs() < 1e-3
        )));
        for action in done.actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value, 36.0);
    }

    #[test]
    fn held_size_slider_matches_native_precision_without_changing_immediate_drag() {
        let (mut s, mut host) = build_host();
        s.dispatch(UiAction::SetToolSetting { id: "size".into(), value: 18.0 }).unwrap();
        host.update_snapshot(Arc::new(snapshot_of(&s)), 2);
        host.build_scene([1440.0, 900.0], 1.0, Some(true), 2);
        let track = host.hits().iter().find_map(|(rect, hit)| {
            host.parts().with_panel(*hit, |p, part| match part {
                PanelPart::Slider { id: SliderId::ToolSetting("size"), track_offset, .. }
                    if p == Panel::ToolSettings => Some(track_offset.translate(rect.x, rect.y)),
                _ => None,
            }).flatten()
        }).expect("painted size track");
        let pos = [track.x + track.width * 0.5, track.y + track.height * 0.5];
        let next = [pos[0] + track.width * 0.2, pos[1]];
        let numeric = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().numeric.clone();
        let direct_fill = 0.5 + ((next[0] - track.x).floor() - (pos[0] - track.x).floor()) / track.width;
        let direct_value = crate::panel_ctx::resolve_slider_position(&numeric, 32.0, direct_fill);
        let mut send = |phase, point, now| {
            let out = host.dispatch_pointer(PointerEvent::mouse(MouseButton::Primary, phase, point, [1440.0, 900.0], now));
            for action in out.actions() { s.dispatch(action).unwrap(); }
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
        for action in escaped.actions() { s.dispatch(action).unwrap(); }
        assert_eq!(s.state().brush.diameter, 48.0, "Escape restores the value before the new gesture");
    }

    #[test]
    fn wheel_over_numeric_readout_and_slider_steps_value_and_a11y_readout_bounds_match_rendered_box() {
        let (s, mut host) = build_host();
        let initial = s.state().tool_settings.iter().find(|ts| ts.id == "size").unwrap().value;
        let readout_r = find_readout_rect(&host, "size");
        let slider_r = find_slider_rect(&host, "size");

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
        let stepped1 = w1.actions().into_iter().find_map(|a| match a {
            UiAction::SetToolSetting { id, value: v } if id == "size" => Some(v),
            _ => None,
        }).expect("wheel on readout emits value");
        assert!(stepped1 > initial);

        let w2 = host.scroll_event([slider_r.x + slider_r.width * 0.5, slider_r.y + slider_r.height * 0.5], [0.0, 1.0], 710);
        assert!(w2.consumed);
        let stepped2 = w2.actions().into_iter().find_map(|a| match a {
            UiAction::SetToolSetting { id, value: v } if id == "size" => Some(v),
            _ => None,
        }).expect("wheel on slider emits value");
        assert!(stepped2 < stepped1);
    }
}
