use ctk::{
    Checkbox, Flex, Grid, ImeCursorState, Interaction, Main, PointerPhase, ScrollAreaKey,
    ScrollView, SegmentedControl, SegmentedItem, SliderGroup, Span, Update, hash_key, place,
};
use ctk_scene::{CursorIcon, Radii, Rect, Size, TextAlign};
use layer_core::{EffectValue, GradientDefinition};
use layer_ui::{
    ColorPickerAction, CommandId, CommandState, NativeCopy, NumericKind, Panel,
    PanelScrollMeasurement, PropertyControl, ToolActionGroup, ToolActionRow, ToolOption,
    ToolSetItem, ToolSetting, UiAction, UiSnapshot,
};
use layer_ui_kit::components::controls::{
    TextRole, paint_choice_grid_cell, paint_tool_action_button,
};
use layer_ui_kit::components::number_row::{
    NUMBER_ROW_HEIGHT, NumberRow, NumberRowMode, NumericControlAction, NumericControlsState,
    NumericControlsUpdate, RANGE_ROW_HEIGHT, RangeSliderRow,
};
use layer_ui_kit::metrics::tool_settings::*;
use layer_ui_kit::{CapyCheckbox, CapyClass};

use crate::SliderId;
use crate::a11y::slider_node_id;
use crate::inventory::ElementKind;
use crate::panel_ctx::{PanelContentContext, resolve_slider_fill_and_text};
use crate::panels::{
    AppIntent, AppSliderGroup, PanelDeps, PanelEvent, PanelEventCtx, PanelMeasureContext,
    PanelModule, PanelPart, PanelPartKey, dispatch_standard_panel_event,
};

const POLICY_SCROLL_OVERSCAN: f32 = 80.0;
const POLICY_TAG_READOUT: u8 = 41;
const POLICY_TAG_LABEL: u8 = 42;
const POLICY_TAG_DIAL: u8 = 43;
const POLICY_TAG_RANGE: u8 = 44;
const POLICY_MIN_BESIDE_WIDTH: f32 = 160.0;

pub struct ToolSettingsPanel {
    pub(crate) sliders: AppSliderGroup,
    pub(crate) scroll: ScrollView<AppIntent>,
    controls: NumericControlsState<&'static str>,
    extra_rev: u64,
}

impl ToolSettingsPanel {
    pub fn new(scroll_key: ScrollAreaKey) -> Self {
        Self {
            sliders: SliderGroup::with_filter(|id| matches!(id, SliderId::ToolSetting(_))),
            scroll: ScrollView::new(scroll_key),
            controls: NumericControlsState::new(),
            extra_rev: 0,
        }
    }

    pub(crate) fn extra_revision(&self) -> u64 { self.extra_rev }
    pub(crate) fn has_extra_interaction(&self) -> bool { self.controls.is_active() }
    pub(crate) fn ime_state(&mut self) -> Option<ImeCursorState> { self.controls.ime_state() }

    fn apply_controls_update(
        &mut self,
        upd: NumericControlsUpdate<&'static str>,
        mut alloc_seq: impl FnMut() -> u64,
    ) -> Update<AppIntent> {
        let mut out = if upd.consumed { Update::consumed() } else { Update::ignored() };
        if upd.capture { out = out.with_capture(); }
        if upd.release { out = out.with_release(); }
        if upd.rebuild {
            self.extra_rev = self.extra_rev.wrapping_add(1);
            out.rebuild = true;
        }
        for action in upd.actions {
            match action {
                NumericControlAction::SetValue { id, value, phase, commit } => {
                    let seq = commit.then(&mut alloc_seq);
                    let msg = AppIntent::Ui(UiAction::ToolSettingContact {
                        id: id.into(), phase, value: Some(value),
                    });
                    self.extra_rev = self.extra_rev.wrapping_add(1);
                    out.merge(self.sliders.set_value(SliderId::ToolSetting(id), value, seq, msg));
                }
                NumericControlAction::Reset(id) => {
                    out.push_intent(AppIntent::Ui(UiAction::ResetToolSetting { id: id.into() }));
                }
            }
        }
        out
    }
}

impl PanelModule for ToolSettingsPanel {
    fn panel(&self) -> Panel { Panel::ToolSettings }
    fn deps(&self) -> PanelDeps {
        PanelDeps::BRUSH_TOOL_SETTINGS
            .union(PanelDeps::COMMANDS)
            .union(PanelDeps::BRUSH_TOOL_SET)
            .union(PanelDeps::BRUSH_COLORS)
    }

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
        if body.width < MIN_BODY_SIZE || body.height < MIN_BODY_SIZE { return; }
        let m = ctx.theme.metrics;
        let viewport = place(
            body, Span::inset(PAD, MIN_VIEWPORT_WIDTH), Span::inset(PAD, MIN_VIEWPORT_HEIGHT),
        );
        if ctx.snapshot.document.layer_tools.tool.picks_color() {
            paint_color_picker_settings(ctx, viewport);
            return;
        }
        let rows = build_rows(ctx.snapshot);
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
                match &rows[idx] {
                    ToolSettingsRow::Heading(title) => {
                        let tr = place(
                            r, Span::FILL, Span::start(HEADING_TOP_OFFSET, m.typography.sm.line_height),
                        );
                        ctx.text(tr, title, TextRole::SectionHeading, TextAlign::Start);
                    }
                    ToolSettingsRow::Setting(s) => self.paint_setting_row(ctx, s, r),
                    ToolSettingsRow::Range { label, bounds } => self.paint_range_row(ctx, label, *bounds, r),
                    ToolSettingsRow::Beside { choice_items, columns, settings } => {
                        self.paint_beside_row(ctx, idx, choice_items, *columns, settings, r, row_gap);
                    }
                    ToolSettingsRow::Choice { label, labeled: true, segmented: true, items, .. } => {
                        let count = items.len().max(1);
                        let seg_w = (count as f32 * SEG_BTN_SIZE).min(r.width * LABELED_SEG_MAX_RATIO);
                        let lh = m.typography.body.line_height;
                        let lr = Rect::new(
                            r.x, r.y + (r.height - lh) * 0.5,
                            (r.width - seg_w - m.spacing.md).max(LABELED_SEG_LABEL_MIN_WIDTH), lh,
                        );
                        ctx.text(lr, label, TextRole::Body, TextAlign::Start);
                        let seg_r = Rect::new(
                            r.max_x() - seg_w, r.y + (r.height - SEG_BTN_SIZE) * 0.5,
                            seg_w, SEG_BTN_SIZE,
                        );
                        paint_segmented_choices(ctx, seg_r, idx, items, true);
                    }
                    ToolSettingsRow::Choice { label, segmented: true, items, .. } => {
                        let seg_r = if label.is_empty() { r } else {
                            let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
                            ctx.text(lr, label, TextRole::CaptionSecondary, TextAlign::Start);
                            Rect::new(r.x, r.y + m.typography.label.line_height, r.width, CHOICE_SEG_HEIGHT)
                        };
                        paint_segmented_choices(ctx, seg_r, idx, items, true);
                    }
                    ToolSettingsRow::Choice { label, columns: Some(cols), items, .. } => {
                        let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
                        ctx.text(lr, label, TextRole::CaptionSecondary, TextAlign::Start);
                        let grid_r = Rect::new(
                            r.x, r.y + m.typography.label.line_height, r.width,
                            (r.height - m.typography.label.line_height).max(SEG_BTN_SIZE),
                        );
                        paint_choice_grid(ctx, grid_r, idx, (*cols).max(1) as usize, items);
                    }
                    ToolSettingsRow::Choice { label, items, .. } => {
                        let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
                        ctx.text(lr, label, TextRole::CaptionSecondary, TextAlign::Start);
                        let btn_r = Rect::new(r.x, r.y + m.typography.label.line_height, r.width, SEG_BTN_SIZE);
                        let sel = items.iter().find(|i| i.selected).or_else(|| items.first());
                        let key = hash_key((5u8, idx));
                        let next_action = next_enabled_action(items).map(|a| (key, a));
                        let icon = sel.filter(|i| !i.icon.is_empty()).map(|i| i.icon);
                        ctx.menu_button(btn_r, icon, sel.map_or("", |i| i.label.as_ref()), next_action);
                    }
                    ToolSettingsRow::CheckItem(item) => paint_checkbox(
                        ctx, r, hash_key((1u8, idx)), item.selected, item.label.as_ref(),
                        item.enabled, item.action.clone(),
                    ),
                    ToolSettingsRow::Gradient(control) => {
                        let bar_r = place(
                            r, Span::FILL,
                            Span::start(m.typography.label.line_height, m.typography.header.line_height),
                        );
                        let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
                        ctx.record(ElementKind::CustomDrawing, bar_r, None);
                        ctx.text(lr, control.label.as_str(), TextRole::CaptionSecondary, TextAlign::Start);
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
                        let btn_state = ctx.action_state(key, state.enabled)
                            .with(Interaction::SELECTED, state.selected);
                        ctx.control_button(r, state.label.as_ref(), true, btn_state);
                        if state.enabled { ctx.push_action_hit(r, key, UiAction::Invoke { command: state.id }); }
                    }
                    ToolSettingsRow::CommandGroup { label, segmented: true, commands } => {
                        let seg_r = if label.is_empty() { r } else {
                            let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
                            ctx.text(lr, label, TextRole::CaptionSecondary, TextAlign::Start);
                            Rect::new(r.x, r.y + m.typography.label.line_height, r.width, SEG_BTN_SIZE)
                        };
                        paint_command_segmented(ctx, seg_r, idx, commands);
                    }
                    ToolSettingsRow::CommandGroup { label, segmented: false, commands } => {
                        let lr = place(r, Span::FILL, Span::start(0.0, m.typography.sm.line_height));
                        ctx.text(lr, label, TextRole::CaptionSecondary, TextAlign::Start);
                        let btn_r = Rect::new(r.x, r.y + m.typography.label.line_height, r.width, SEG_BTN_SIZE);
                        let sel = commands.iter().find(|c| c.selected).or_else(|| commands.first());
                        let key = hash_key((6u8, idx));
                        let next_action = next_enabled_command(commands).map(|c| (key, UiAction::Invoke { command: c }));
                        ctx.menu_button(btn_r, sel.and_then(|c| c.icon), sel.map_or("", |c| c.label.as_ref()), next_action);
                    }
                    ToolSettingsRow::ActionRow { row_kind, commands } => {
                        paint_tool_action_row(ctx, r, idx, *row_kind, commands, brush_changed);
                    }
                }
            }
        });
    }

    fn event(&mut self, event: PanelEvent<'_, '_>) -> Update<AppIntent> {
        match event {
            PanelEvent::Pointer { event, part, hit_rect, ctx } => {
                if let Some(upd) = self.controls.continue_pointer(event, ctx.scale) {
                    return self.apply_controls_update(upd, || ctx.alloc_action_seq());
                }
                if let Some(upd) = self.handle_pointer_down(event, part, hit_rect, ctx) {
                    return upd;
                }
                let mut combined = Update::ignored();
                if event.phase == PointerPhase::Down && self.controls.is_editing()
                    && let Some(upd) = self.controls.handle_focus_lost()
                {
                    combined = self.apply_controls_update(upd, || ctx.alloc_action_seq());
                }
                combined.merge(dispatch_standard_panel_event(
                    Some(&mut self.scroll),
                    Some(&mut self.sliders),
                    PanelEvent::Pointer { event, part, hit_rect, ctx },
                ));
                combined
            }
            PanelEvent::Key { key, ctx, .. } => {
                if let Some(upd) = self.controls.handle_key(key) {
                    return self.apply_controls_update(upd, || ctx.alloc_action_seq());
                }
                Update::ignored()
            }
            PanelEvent::Ime(ime) => {
                if self.controls.handle_ime(ime) {
                    self.extra_rev = self.extra_rev.wrapping_add(1);
                    return Update::consumed().with_rebuild();
                }
                Update::ignored()
            }
            PanelEvent::FocusLost(_) => {
                if let Some(upd) = self.controls.handle_focus_lost() {
                    return self.apply_controls_update(upd, || 0);
                }
                Update::ignored()
            }
            PanelEvent::Cancel => {
                let upd = self.controls.cancel();
                let mut out = self.apply_controls_update(upd, || 0);
                out.merge(dispatch_standard_panel_event(
                    Some(&mut self.scroll), Some(&mut self.sliders), PanelEvent::Cancel,
                ));
                out
            }
            other => dispatch_standard_panel_event(Some(&mut self.scroll), Some(&mut self.sliders), other),
        }
    }
}

impl ToolSettingsPanel {
    fn paint_setting_row(&self, ctx: &mut PanelContentContext<'_>, s: &ToolSetting, rect: Rect) {
        let id = SliderId::ToolSetting(s.id);
        let value = ctx.slider_value(&id, s.value);
        let (fill, readout) = resolve_slider_fill_and_text(&s.numeric, value);
        let node = ctx.scoped_node(slider_node_id(ctx.panel, &id));
        let row_state = ctx.interaction_for_part(&PanelPartKey::Slider(id.clone()), Some(node));
        let readout_key = hash_key((POLICY_TAG_READOUT, s.id));
        let readout_state = ctx.interaction_for_action(readout_key, None);
        let editing_geom = self.controls.editing_geometry(s.id);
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

        let track_hit = if let Some(tr) = layout.track_rect {
            let top = tr.y - ctx.theme.metrics.spacing.md;
            Rect::new(rect.x, top, (layout.readout_rect.x - rect.x).max(tr.width), rect.max_y() - top)
        } else { rect };
        ctx.bind_slider(id, thumb_tx, thumb_track, false, Some(track_hit), &s.numeric, value);
        ctx.push_part_cursor(
            layout.label_rect, CursorIcon::Default,
            PanelPart::Action { key: hash_key((POLICY_TAG_LABEL, s.id)), action: UiAction::ResetToolSetting { id: s.id.into() } },
        );
        ctx.push_part_cursor(
            layout.readout_rect,
            if editing_geom.is_some() { CursorIcon::Text } else { CursorIcon::NsResize },
            PanelPart::Action { key: readout_key, action: UiAction::SetToolSetting { id: s.id.into(), value } },
        );
        if let Some(dial_r) = layout.dial_rect {
            ctx.push_part_cursor(
                dial_r, CursorIcon::Pointer,
                PanelPart::Action { key: hash_key((POLICY_TAG_DIAL, s.id)), action: UiAction::SetToolSetting { id: s.id.into(), value } },
            );
        }
    }

    fn paint_range_row(&self, ctx: &mut PanelContentContext<'_>, label: &str, bounds: [&ToolSetting; 2], rect: Rect) {
        let [lo, hi] = bounds;
        let lo_val = ctx.slider_value(&SliderId::ToolSetting(lo.id), lo.value);
        let hi_val = ctx.slider_value(&SliderId::ToolSetting(hi.id), hi.value);
        let (lo_fill, lo_text) = resolve_slider_fill_and_text(&lo.numeric, lo_val);
        let (hi_fill, hi_text) = resolve_slider_fill_and_text(&hi.numeric, hi_val);
        let readout = format!("{lo_text} – {hi_text}");
        let key = hash_key((POLICY_TAG_RANGE, lo.id, hi.id));
        let state = ctx.interaction_for_action(key, None);
        let (active_handle, focused_handle) = self.controls.active_range_handles([lo.id, hi.id]);
        let layout = RangeSliderRow {
            rect, label, readout: readout.as_str(), low: lo_fill, high: hi_fill,
            active_handle, focused_handle, state,
        }
        .paint(&mut ctx.paint, ctx.theme);
        ctx.record(ElementKind::Slider, layout.slider_rect, Some(label));
        ctx.record(ElementKind::TextRun, layout.label_rect, Some(label));
        ctx.record(ElementKind::TextRun, layout.readout_rect, Some(readout.as_str()));
        ctx.push_part_cursor(
            layout.slider_rect, CursorIcon::EwResize,
            PanelPart::Action { key, action: UiAction::SetToolSetting { id: lo.id.into(), value: lo_val } },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_beside_row(
        &self, ctx: &mut PanelContentContext<'_>, row_idx: usize, choice_items: &[ToolSetItem],
        columns: u8, settings: &[&ToolSetting], rect: Rect, gap: f32,
    ) {
        let cols = columns.max(1) as usize;
        let grid_rows = choice_items.len().div_ceil(cols).max(1);
        let grid_h = grid_rows as f32 * SEG_BTN_SIZE + grid_rows.saturating_sub(1) as f32 * gap;
        if rect.width < POLICY_MIN_BESIDE_WIDTH {
            paint_choice_grid(ctx, Rect::new(rect.x, rect.y, rect.width, grid_h), row_idx, cols, choice_items);
            let mut y = rect.y + grid_h + gap;
            for s in settings {
                self.paint_setting_row(ctx, s, Rect::new(rect.x, y, rect.width, NUMBER_ROW_HEIGHT));
                y += NUMBER_ROW_HEIGHT + gap;
            }
            return;
        }
        let grid_w = (cols as f32 * SEG_BTN_SIZE + cols.saturating_sub(1) as f32 * gap).min(rect.width * 0.5);
        let grid_r = Rect::new(rect.x, rect.y + (rect.height - grid_h).max(0.0) * 0.5, grid_w, grid_h);
        paint_choice_grid(ctx, grid_r, row_idx, cols, choice_items);
        let sx = grid_r.max_x() + ctx.theme.metrics.spacing.lg;
        let sw = (rect.max_x() - sx).max(LABELED_SEG_LABEL_MIN_WIDTH);
        let mut y = rect.y;
        for s in settings {
            self.paint_setting_row(ctx, s, Rect::new(sx, y, sw, NUMBER_ROW_HEIGHT));
            y += NUMBER_ROW_HEIGHT + gap;
        }
    }

    fn handle_pointer_down(
        &mut self, event: &ctk::PointerEvent, part: Option<&PanelPart>, hit_rect: Rect,
        ctx: &mut PanelEventCtx<'_>,
    ) -> Option<Update<AppIntent>> {
        if event.phase != PointerPhase::Down { return None; }
        let Some(PanelPart::Action { key, action }) = part else { return None };
        let snap = ctx.snapshot?;
        if let Some([lo, hi]) = find_range_by_key(snap, *key) {
            let vals = [
                self.sliders.optimistic_value(&SliderId::ToolSetting(lo.id)).unwrap_or(lo.value),
                self.sliders.optimistic_value(&SliderId::ToolSetting(hi.id)).unwrap_or(hi.value),
            ];
            let upd = self.controls.begin_range([lo.id, hi.id], event, hit_rect, vals, [lo.numeric.clone(), hi.numeric.clone()]);
            return Some(self.apply_controls_update(upd, || ctx.alloc_action_seq()));
        }
        match action {
            UiAction::ResetToolSetting { id } => {
                let s = find_setting(snap, id)?;
                if hash_key((POLICY_TAG_LABEL, s.id)) != *key { return None; }
                let upd = self.controls.label_click(s.id, event.pos, event.now_ns, &s.numeric);
                Some(self.apply_controls_update(upd, || ctx.alloc_action_seq()))
            }
            UiAction::SetToolSetting { id, .. } => {
                let s = find_setting(snap, id)?;
                let cur = self.sliders.optimistic_value(&SliderId::ToolSetting(s.id)).unwrap_or(s.value);
                if hash_key((POLICY_TAG_READOUT, s.id)) == *key {
                    let upd = self.controls.begin_field(s.id, event, hit_rect, cur, ctx.scale, s.numeric.clone());
                    return Some(self.apply_controls_update(upd, || ctx.alloc_action_seq()));
                }
                if hash_key((POLICY_TAG_DIAL, s.id)) == *key {
                    let upd = self.controls.begin_dial(s.id, event, hit_rect, cur, s.numeric.clone());
                    return Some(self.apply_controls_update(upd, || ctx.alloc_action_seq()));
                }
                None
            }
            _ => None,
        }
    }
}

fn find_setting<'a>(snap: &'a UiSnapshot, id: &str) -> Option<&'a ToolSetting> {
    snap.brush.tool_settings.iter().find(|s| s.id == id).or_else(|| {
        snap.brush.tool_extra.iter().find_map(|opt| match opt {
            ToolOption::Numeric(s) if s.id == id => Some(s),
            ToolOption::Range { bounds, .. } => bounds.iter().find(|s| s.id == id),
            _ => None,
        })
    })
}

fn find_range_by_key(snap: &UiSnapshot, key: u64) -> Option<[&ToolSetting; 2]> {
    for opt in &snap.brush.tool_extra {
        if let ToolOption::Range { bounds: [lo, hi], .. } = opt
            && hash_key((POLICY_TAG_RANGE, lo.id, hi.id)) == key
        { return Some([lo, hi]); }
    }
    let mut iter = snap.brush.tool_settings.iter().peekable();
    while let Some(s) = iter.next() {
        if s.id == "tonal_lower" && let Some(&next) = iter.peek() && next.id == "tonal_upper"
            && hash_key((POLICY_TAG_RANGE, s.id, next.id)) == key
        { return Some([s, next]); }
    }
    None
}

fn paint_color_picker_settings(ctx: &mut PanelContentContext<'_>, viewport: Rect) {
    let m = ctx.theme.metrics;
    let picker = &ctx.snapshot.brush.color_picker;
    let copy = NativeCopy::new(&ctx.snapshot.settings.localization).sampler;
    let mut y = viewport.y;
    if !picker.calibrating {
        let lr = Rect::new(viewport.x, y, viewport.width, m.typography.sm.line_height);
        ctx.text(lr, copy.source.as_ref(), TextRole::SectionHeading, TextAlign::Start);
        y += lr.height + m.spacing.sm;
        let seg_r = Rect::new(viewport.x, y, viewport.width, SEG_BTN_SIZE);
        let items = [
            SegmentedItem {
                label: Some(copy.visible_color.as_ref()), icon: None, selected: !picker.layer,
                state: ctx.action_state(hash_key((80u8, 0u8)), true),
            },
            SegmentedItem {
                label: Some(copy.selected_layer.as_ref()), icon: None, selected: picker.layer,
                state: ctx.action_state(hash_key((80u8, 1u8)), picker.can_sample_layer),
            },
        ];
        let mut rects = Vec::new();
        SegmentedControl { class: CapyClass, rect: seg_r, items: &items }
            .paint_linked(&mut ctx.paint, ctx.theme, false, |idx, sr, _| rects.push((idx, sr)));
        for (idx, sr) in rects {
            if idx == 0 || picker.can_sample_layer {
                ctx.push_action_hit(
                    sr, hash_key((80u8, idx as u8)),
                    UiAction::ColorPicker { action: ColorPickerAction::Source { layer: idx == 1 } },
                );
            }
        }
        y += seg_r.height + m.spacing.md;
    }
    let lr = Rect::new(viewport.x, y, viewport.width, m.typography.sm.line_height);
    ctx.text(lr, copy.sample_size.as_ref(), TextRole::SectionHeading, TextAlign::Start);
    y += lr.height + m.spacing.sm;
    let seg_r = Rect::new(viewport.x, y, viewport.width, SEG_BTN_SIZE);
    let labels: Vec<(u32, String)> = picker.sample_sizes.iter().map(|&w| {
        let lbl = copy.sizes.iter().find(|(val, _)| *val == w)
            .map(|(_, s)| s.to_string()).unwrap_or_else(|| format!("{w}×{w}"));
        (w, lbl)
    }).collect();
    let seg_items: Vec<SegmentedItem<'_>> = labels.iter().enumerate().map(|(i, (w, lbl))| SegmentedItem {
        label: Some(lbl.as_str()), icon: None, selected: picker.sample_width == *w,
        state: ctx.action_state(hash_key((81u8, i)), true),
    }).collect();
    let mut rects = Vec::new();
    SegmentedControl { class: CapyClass, rect: seg_r, items: &seg_items }
        .paint_linked(&mut ctx.paint, ctx.theme, false, |idx, sr, _| rects.push((idx, sr)));
    for (idx, sr) in rects {
        ctx.push_action_hit(sr, hash_key((81u8, idx)), UiAction::SetColorSampleSize { width: labels[idx].0 });
    }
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

fn paint_segmented_choices(
    ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, items: &[ToolSetItem], use_icons: bool,
) {
    ctx.record(ElementKind::Segmented, rect, None);
    let seg_items: Vec<SegmentedItem<'_>> = items.iter().enumerate().map(|(i, item)| {
        let icon = (use_icons && !item.icon.is_empty()).then_some(item.icon);
        SegmentedItem {
            label: icon.is_none().then_some(item.label.as_ref()), icon, selected: item.selected,
            state: ctx.action_state(hash_key((4u8, row_idx, i)), item.enabled),
        }
    }).collect();
    let mut rects = Vec::with_capacity(items.len());
    SegmentedControl { class: CapyClass, rect, items: &seg_items }
        .paint_linked(&mut ctx.paint, ctx.theme, false, |idx, sr, _| rects.push((idx, sr)));
    for (idx, sr) in rects {
        let item = &items[idx];
        ctx.record(ElementKind::Toggle, sr, Some(item.label.as_ref()));
        if use_icons && !item.icon.is_empty() { ctx.record(ElementKind::Icon, sr, Some(item.icon)); }
        else { ctx.record(ElementKind::TextRun, sr, Some(item.label.as_ref())); }
        if item.enabled { ctx.push_action_hit(sr, hash_key((4u8, row_idx, idx)), item.action.clone()); }
    }
}

fn paint_command_segmented(
    ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, commands: &[&CommandState],
) {
    ctx.record(ElementKind::Segmented, rect, None);
    let seg_items: Vec<SegmentedItem<'_>> = commands.iter().enumerate().map(|(i, cmd)| SegmentedItem {
        label: cmd.icon.is_none().then_some(cmd.label.as_ref()), icon: cmd.icon,
        selected: cmd.selected, state: ctx.action_state(hash_key((7u8, row_idx, i)), cmd.enabled),
    }).collect();
    let mut rects = Vec::with_capacity(commands.len());
    SegmentedControl { class: CapyClass, rect, items: &seg_items }
        .paint_linked(&mut ctx.paint, ctx.theme, false, |idx, sr, _| rects.push((idx, sr)));
    for (idx, sr) in rects {
        let cmd = commands[idx];
        ctx.record(ElementKind::Toggle, sr, Some(cmd.label.as_ref()));
        if let Some(icon) = cmd.icon { ctx.record(ElementKind::Icon, sr, Some(icon)); }
        else { ctx.record(ElementKind::TextRun, sr, Some(cmd.label.as_ref())); }
        if cmd.enabled {
            ctx.push_action_hit(sr, hash_key((7u8, row_idx, idx)), UiAction::Invoke { command: cmd.id });
        }
    }
}

fn paint_choice_grid(
    ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, cols: usize, items: &[ToolSetItem],
) {
    let gap = ctx.theme.metrics.spacing.sm;
    let grid = Grid::new(cols.max(1), SEG_BTN_SIZE).gap(gap, gap);
    for (i, item) in items.iter().enumerate() {
        let r = grid.cell(rect.width, i).translate(rect.x, rect.y);
        let key = hash_key((8u8, row_idx, i));
        let state = ctx.action_state(key, item.enabled).with(Interaction::SELECTED, item.selected);
        let (ir, tr) = paint_choice_grid_cell(&mut ctx.paint, ctx.theme, r, item.icon, item.label.as_ref(), state);
        ctx.record(ElementKind::Toggle, r, Some(item.label.as_ref()));
        if let Some(ir) = ir { ctx.record(ElementKind::Icon, ir, Some(item.icon)); }
        if let Some(tr) = tr { ctx.record(ElementKind::TextRun, tr, Some(item.label.as_ref())); }
        if item.enabled { ctx.push_action_hit(r, key, item.action.clone()); }
    }
}

fn paint_tool_action_row(
    ctx: &mut PanelContentContext<'_>, rect: Rect, row_idx: usize, row_kind: ToolActionRow,
    commands: &[&CommandState], brush_changed: bool,
) {
    if commands.is_empty() { return; }
    let (m, gap, count) = (ctx.theme.metrics, ctx.theme.metrics.spacing.sm, commands.len());
    let item_w = ((rect.width - gap * count.saturating_sub(1) as f32) / count as f32).max(SEG_BTN_SIZE);
    for (i, cmd) in commands.iter().enumerate() {
        let br = Rect::new(rect.x + i as f32 * (item_w + gap), rect.y, item_w, rect.height);
        let key = hash_key((9u8, row_idx, i));
        let state = ctx.action_state(key, cmd.enabled).with(Interaction::SELECTED, cmd.selected);
        if row_kind.icon_only() && let Some(icon) = cmd.icon {
            ctx.icon_button(ElementKind::Button, br, m.radius.control, icon, m.icon.md, state, false);
        } else {
            let is_edit = cmd.id == CommandId::EditBrush;
            let tr = paint_tool_action_button(
                &mut ctx.paint, ctx.theme, br, cmd.icon, cmd.label.as_ref(),
                is_edit, is_edit && brush_changed, state,
            );
            ctx.record(ElementKind::Button, br, Some(cmd.label.as_ref()));
            ctx.record(ElementKind::TextRun, tr, Some(cmd.label.as_ref()));
        }
        if cmd.enabled { ctx.push_action_hit(br, key, UiAction::Invoke { command: cmd.id }); }
    }
}

fn next_enabled_action(items: &[ToolSetItem]) -> Option<UiAction> {
    let enabled: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i.enabled).map(|(idx, _)| idx).collect();
    if enabled.is_empty() { return None; }
    let cur = enabled.iter().position(|&idx| items[idx].selected).unwrap_or(0);
    Some(items[enabled[(cur + 1) % enabled.len()]].action.clone())
}

fn next_enabled_command(commands: &[&CommandState]) -> Option<CommandId> {
    let enabled: Vec<usize> = commands.iter().enumerate().filter(|(_, c)| c.enabled).map(|(idx, _)| idx).collect();
    if enabled.is_empty() { return None; }
    let cur = enabled.iter().position(|&idx| commands[idx].selected).unwrap_or(0);
    Some(commands[enabled[(cur + 1) % enabled.len()]].id)
}

enum ToolSettingsRow<'a> {
    Heading(&'a str),
    Setting(&'a ToolSetting),
    Range { label: &'a str, bounds: [&'a ToolSetting; 2] },
    Beside { choice_items: &'a [ToolSetItem], columns: u8, settings: Vec<&'a ToolSetting> },
    Choice { label: &'a str, labeled: bool, segmented: bool, columns: Option<u8>, items: &'a [ToolSetItem] },
    CheckItem(&'a ToolSetItem),
    Gradient(&'a PropertyControl),
    Action { state: &'a CommandState, checkable: bool },
    CommandGroup { label: String, segmented: bool, commands: Vec<&'a CommandState> },
    ActionRow { row_kind: ToolActionRow, commands: Vec<&'a CommandState> },
}

impl ToolSettingsRow<'_> {
    fn height(&self, width: f32, gap: f32) -> f32 {
        match self {
            Self::Heading(_) => HEADING_HEIGHT,
            Self::Setting(_) => NUMBER_ROW_HEIGHT,
            Self::Range { .. } => RANGE_ROW_HEIGHT,
            Self::Beside { choice_items, columns, settings } => {
                let grid_rows = choice_items.len().div_ceil((*columns).max(1) as usize).max(1);
                let grid_h = grid_rows as f32 * SEG_BTN_SIZE + grid_rows.saturating_sub(1) as f32 * gap;
                let set_h = settings.len() as f32 * NUMBER_ROW_HEIGHT + settings.len().saturating_sub(1) as f32 * gap;
                if width < POLICY_MIN_BESIDE_WIDTH { grid_h + gap + set_h } else { grid_h.max(set_h) }
            }
            Self::Choice { labeled: true, segmented: true, .. } => SEGMENTED_HEIGHT,
            Self::Choice { label: "", segmented: true, .. } => SEGMENTED_HEIGHT,
            Self::Choice { columns: Some(cols), items, .. } => {
                let rows = items.len().div_ceil((*cols).max(1) as usize).max(1);
                HEADING_HEIGHT + rows as f32 * SEG_BTN_SIZE + rows.saturating_sub(1) as f32 * gap
            }
            Self::Choice { .. } => CHOICE_HEIGHT,
            Self::CheckItem(_) | Self::Action { .. } => CHECK_HEIGHT,
            Self::Gradient(_) => GRADIENT_HEIGHT,
            Self::CommandGroup { label, segmented: true, .. } if label.is_empty() => SEGMENTED_HEIGHT,
            Self::CommandGroup { .. } => CHOICE_HEIGHT,
            Self::ActionRow { .. } => SEGMENTED_HEIGHT,
        }
    }
}

fn build_rows<'a>(snap: &'a UiSnapshot) -> Vec<ToolSettingsRow<'a>> {
    let (settings, extra, actions) = (&snap.brush.tool_settings, &snap.brush.tool_extra, &snap.brush.tool_actions);
    let loc = &snap.settings.localization;
    let find_cmd = |id: CommandId| snap.commands.iter().find(|c| c.id == id);
    let mut rows = Vec::with_capacity(settings.len() + extra.len() + actions.len() + 8);

    for &group in ToolActionGroup::ALL {
        let cmds: Vec<&CommandState> = group.commands().iter()
            .filter(|&&c| actions.iter().any(|a| a.command == c))
            .filter_map(|&c| find_cmd(c))
            .collect();
        if cmds.is_empty() { continue; }
        let label = if group.segmented() { String::new() } else { group.localized_label(loc).to_string() };
        rows.push(ToolSettingsRow::CommandGroup { label, segmented: group.segmented(), commands: cmds });
    }
    for opt in extra.iter().filter(|o| o.anchor().is_none()) { push_tool_option_rows(&mut rows, opt); }

    let (mut current_group, mut i) = ("", 0);
    while i < settings.len() {
        let setting = &settings[i];
        if current_group != setting.group_id {
            current_group = setting.group_id;
            push_before_rows(&mut rows, extra, setting.id, true);
            let beside = extra.iter().find(|o| matches!(o, ToolOption::Choice { beside: Some(id), .. } if *id == setting.id));
            if !current_group.is_empty() {
                let title = beside.map_or(setting.group.as_ref(), |opt| match opt {
                    ToolOption::Choice { label, .. } => label.as_ref(),
                    _ => setting.group.as_ref(),
                });
                rows.push(ToolSettingsRow::Heading(title));
            }
            push_before_rows(&mut rows, extra, setting.id, false);
            if let Some(ToolOption::Choice { columns: Some(cols), items, .. }) = beside {
                let mut grouped = Vec::new();
                while i < settings.len() && settings[i].group_id == current_group {
                    grouped.push(&settings[i]);
                    i += 1;
                }
                rows.push(ToolSettingsRow::Beside { choice_items: items.as_slice(), columns: *cols, settings: grouped });
                continue;
            } else if let Some(opt) = beside {
                push_tool_option_rows(&mut rows, opt);
            }
        }
        if setting.id == "tonal_lower" && i + 1 < settings.len() && settings[i + 1].id == "tonal_upper" {
            rows.push(ToolSettingsRow::Range { label: setting.group.as_ref(), bounds: [setting, &settings[i + 1]] });
            i += 2;
            continue;
        }
        rows.push(ToolSettingsRow::Setting(setting));
        i += 1;
    }

    for a in actions.iter().filter(|a| a.group().is_none() && a.row().is_none()) {
        if let Some(cmd) = find_cmd(a.command) {
            rows.push(ToolSettingsRow::Action { state: cmd, checkable: a.checkable });
        }
    }
    for &row_kind in ToolActionRow::ALL {
        let cmds: Vec<&CommandState> = row_kind.commands().iter()
            .filter(|&&c| actions.iter().any(|a| a.command == c))
            .filter_map(|&c| find_cmd(c))
            .filter(|cmd| !row_kind.hides_disabled() || cmd.enabled)
            .collect();
        if !cmds.is_empty() { rows.push(ToolSettingsRow::ActionRow { row_kind, commands: cmds }); }
    }
    rows
}

fn push_before_rows<'a>(
    rows: &mut Vec<ToolSettingsRow<'a>>, extra: &'a [ToolOption], setting_id: &str, want_heading: bool,
) {
    for opt in extra {
        if let ToolOption::Choice { before: Some(id), heading, .. } = opt
            && *id == setting_id && heading.is_some() == want_heading
        {
            if let Some(t) = heading { rows.push(ToolSettingsRow::Heading(t.as_ref())); }
            push_tool_option_rows(rows, opt);
        }
    }
}

fn push_tool_option_rows<'a>(rows: &mut Vec<ToolSettingsRow<'a>>, opt: &'a ToolOption) {
    match opt {
        ToolOption::Numeric(s) => rows.push(ToolSettingsRow::Setting(s)),
        ToolOption::Range { label, bounds: [lo, hi], .. } => {
            rows.push(ToolSettingsRow::Range { label: label.as_ref(), bounds: [lo, hi] });
        }
        ToolOption::Choice { label, segmented, labeled, columns, items, .. } => {
            rows.push(ToolSettingsRow::Choice {
                label: label.as_ref(), labeled: *labeled, segmented: *segmented,
                columns: *columns, items: items.as_slice(),
            });
        }
        ToolOption::Checklist { items, .. } => rows.extend(items.iter().map(ToolSettingsRow::CheckItem)),
        ToolOption::Gradient(c) => rows.push(ToolSettingsRow::Gradient(c)),
        ToolOption::Action { state, checkable } => rows.push(ToolSettingsRow::Action { state, checkable: *checkable }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use layer_ui::{Localizer, Platform, UiChange, UiLanguage, UiSession, regions};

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
        UiSession::blank_localized(TestRenderer, [1200, 800], Platform::Gtk, Localizer::shared(UiLanguage::English)).unwrap()
    }

    fn snapshot_of(s: &UiSession<TestRenderer>) -> UiSnapshot {
        UiSnapshot::from_state(s.state(), UiChange { revision: s.state().revision, regions: regions::ALL, ..Default::default() }, 0)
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
        let brush_rows = build_rows(&brush_snap);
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
        let tonal_rows = build_rows(&tonal_snap);
        assert!(tonal_rows.iter().any(|r| matches!(r, ToolSettingsRow::Range { .. })));
        assert!(tonal_rows.iter().any(|r| matches!(r, ToolSettingsRow::CommandGroup { segmented: true, .. })));

        s.dispatch(UiAction::ColorPicker { action: ColorPickerAction::Toggle }).unwrap();
        let picker_snap = snapshot_of(&s);
        assert!(picker_snap.document.layer_tools.tool.picks_color());
    }
}
