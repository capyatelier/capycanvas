use std::sync::Arc;

use layer_core::{BrushSnapshot, Point, Rect, SourceTarget};
use layer_engine::{LiveBrushEdit, LiveContactMetadata, LiveEditNotice, LiveEditStatus};

use super::*;
use crate::brush_settings::{BrushSettingsAction, EditLastStrokeBar, TipTarget};

const LAST_STROKE_OUTLINE_DURATION_NS: u64 = 450_000_000;
const SESSION_GESTURE_PREFIX: u64 = 0x01 << 56;

type RulePlace = (layer_core::BrushTarget, layer_core::BrushSensor, usize);
type ResolvedMappingCurve = (RulePlace, layer_core::BrushCurve);

pub(crate) enum SettingEditKind {
    LiveBrush {
        preset: u32, stored_id: String, before_value: f32, latest_value: f32,
        before_values: Box<crate::brush_settings::BrushValues>, engine_gesture_id: u64,
    },
    Setting { brush_preset: Option<(u32, bool)>, stored_id: Option<String>, before_value: f32 },
    VectorWidth { engine_gesture_id: u64 },
    Liquify,
}

pub(crate) struct ActiveSettingEdit {
    pub id: ContactId,
    pub legacy_zero: bool,
    pub surface: ControlSurface,
    pub setting_id: String,
    pub tap: crate::control_offers::BarTap,
    pub kind: SettingEditKind,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LastStrokeOutline {
    pub target_generation: u64,
    pub target: SourceTarget,
    pub bounds: Rect,
    pub deadline_ns: u64,
}

#[derive(Default)]
pub(super) struct EditLastStrokeSession {
    pub enabled: bool,
    pub active_curve_gesture: Option<u64>,
    pub outline: Option<LastStrokeOutline>,
    pub last_outlined_generation: Option<u64>,
    pub contact_generation: u64,
    pub reported_too_long_generation: Option<u64>,
    next_gesture_id: u64,
}

impl EditLastStrokeSession {
    pub fn alloc_gesture_id(&mut self) -> u64 {
        self.next_gesture_id = self.next_gesture_id.wrapping_add(1).max(1) & 0x00ff_ffff_ffff_ffff;
        SESSION_GESTURE_PREFIX | self.next_gesture_id.max(1)
    }

    pub fn bump_contact_generation(&mut self) {
        self.contact_generation = self.contact_generation.wrapping_add(1);
    }
}

fn rule_place(rules: &[layer_core::BrushMapping], index: usize) -> RulePlace {
    let (target, sensor) = (rules[index].target, rules[index].sensor);
    (target, sensor, rules[..index].iter().filter(|rule| (rule.target, rule.sensor) == (target, sensor)).count())
}

fn mapping_curves_from(brush: &BrushSnapshot) -> Vec<ResolvedMappingCurve> {
    brush.mappings.iter().enumerate().map(|(index, rule)| (rule_place(&brush.mappings, index), rule.curve)).collect()
}

fn apply_grain_texture(
    dst: &mut Option<layer_core::BrushGrain>,
    src: Option<layer_core::BrushGrain>,
) {
    match (dst, src) {
        (Some(dst), Some(src)) => dst.texture = src.texture,
        (dst @ None, Some(src)) => *dst = Some(src),
        (Some(dst), None) => dst.texture = None,
        (None, None) => {}
    }
}

fn apply_matching_curves(
    brush: &mut BrushSnapshot,
    keys: &[crate::BrushCurveKey],
    own_overrides: &std::collections::BTreeSet<crate::BrushCurveKey>,
    resolved_curves: &[ResolvedMappingCurve],
) {
    if keys.is_empty() || brush.mappings.is_empty() {
        return;
    }
    let mut mappings = brush.mappings.to_vec();
    for (index, mapping) in mappings.iter_mut().enumerate() {
        let own = crate::BrushCurveKey::of_rule(&brush.mappings, index);
        let matched = keys.iter().any(|&key| match key {
            crate::BrushCurveKey::Setting(_) => own == Some(key),
            crate::BrushCurveKey::Channel(_) => false,
            crate::BrushCurveKey::Input(input) => {
                crate::PenInput::of(mapping.sensor) == input
                    && own.is_none_or(|k| !own_overrides.contains(&k))
            }
        });
        if matched
            && let Some((_, curve)) = resolved_curves.iter().find(|(place, _)| *place == rule_place(&brush.mappings, index))
        {
            mapping.curve = *curve;
        }
    }
    brush.mappings = mappings.into();
}

fn apply_setting_edits(
    base_preset: u32,
    accepted: &BrushSnapshot,
    edits: &[(String, f32)],
    second_tip_fallback: Option<&layer_core::BrushTip>,
    resolved_curves: &[ResolvedMappingCurve],
) -> Option<BrushSnapshot> {
    let existed: Vec<(layer_core::BrushTarget, layer_core::BrushSensor)> = accepted
        .mappings
        .iter()
        .map(|m| (m.target, m.sensor))
        .collect();
    let mut next = accepted.clone();
    let ordered = edits.iter().filter(|(id, _)| id == "second_mode")
        .chain(edits.iter().filter(|(id, _)| id != "second_mode"));
    for (id, value) in ordered {
        let key = tool_settings::stored(id, &next).to_owned();
        if tool_settings::ignores_second_brush_setting(&next, &key) {
            continue;
        }
        next = tool_settings::edit_value(&next, &key, *value).ok()?;
        if key == "second_mode"
            && let Some(tip) = second_tip_fallback
            && tool_settings::second_tip_image(&next).is_some_and(|t| t.assets().is_empty())
        {
            tool_settings::set_second_tip_image(&mut next, tip.clone());
        }
    }
    let mut settled = tool_settings::settled(base_preset, next);
    if !resolved_curves.is_empty() && !settled.mappings.is_empty() {
        let mut mappings = settled.mappings.to_vec();
        let mut changed = false;
        for (index, mapping) in mappings.iter_mut().enumerate() {
            if !existed.contains(&(mapping.target, mapping.sensor))
                && let Some((_, curve)) = resolved_curves.iter().find(|(place, _)| *place == rule_place(&settled.mappings, index))
            {
                mapping.curve = *curve;
                changed = true;
            }
        }
        if changed {
            settled.mappings = mappings.into();
        }
    }
    Some(settled)
}

fn live_notice_message(notice: LiveEditNotice, l: &Localizer) -> String {
    let id = match notice {
        LiveEditNotice::TooLong => MessageId::BRUSH_EDIT_LAST_STROKE_TOO_LONG,
        LiveEditNotice::TooManyDabs => MessageId::BRUSH_EDIT_LAST_STROKE_TOO_MANY_DABS,
        LiveEditNotice::OutOfMemory => MessageId::BRUSH_EDIT_LAST_STROKE_OUT_OF_MEMORY,
        LiveEditNotice::QueueFull | LiveEditNotice::CouldNotRedraw => {
            MessageId::BRUSH_EDIT_LAST_STROKE_COULD_NOT_REDRAW
        }
    };
    l.text(id).to_string()
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn panel_visible(&self, panel: Panel) -> bool {
        let layout = &self.state.workspace.layout;
        let phone = self.phone_layout().is_some();
        let zen = if phone { self.state.phone.hidden } else { self.state.workspace.zen_mode };
        let docked = !phone
            && layout.active_panel(panel) == Some(panel)
            && layout.panel_group(panel).is_some_and(|group| {
                (!zen || self.zen_keeps(group))
                    && layout
                        .collapsed_column_for_group(group)
                        .is_none_or(|column| layout.column_stack(column).open_column == Some(column))
            });
        let popups = &self.state.customization;
        docked
            || !zen
                && popups
                    .drawer
                    .iter()
                    .chain(&popups.column_drawers)
                    .any(|d| d.columns.iter().any(|c| c.contains(&panel)))
    }

    pub(super) fn edit_last_stroke_control_presented(&self) -> bool {
        if !self.state.command_available(CommandId::EditLastStroke) || self.rendering_suspended {
            return false;
        }
        let in_brush_window = self
            .state
            .brush_settings
            .as_ref()
            .is_some_and(|view| view.edit_last_stroke.is_some());
        let in_tool_panel = self.state.key_settings.is_some()
            && self
                .state
                .tool_actions
                .iter()
                .any(|action| action.command == CommandId::EditLastStroke)
            && self.panel_visible(Panel::ToolSettings);
        in_brush_window || in_tool_panel
    }

    pub(super) fn sync_edit_last_stroke_presentation(&mut self) -> u32 {
        let kept_in_library = self.state.brush_settings.as_ref().is_some_and(|view| {
            view.page == crate::brush_library::LibraryPage::Library && self.brush_editable()
        });
        if !self.edit_last_stroke.enabled || self.edit_last_stroke_control_presented() || kept_in_library {
            return 0;
        }
        self.disable_edit_last_stroke()
    }

    pub(super) fn has_active_live_slider(&self) -> bool {
        matches!(
            self.controls.active_setting,
            Some(control_offers::ActiveSettingEdit { kind: control_offers::SettingEditKind::LiveBrush { .. }, .. })
        )
    }

    pub(super) fn disable_edit_last_stroke(&mut self) -> u32 {
        if !self.edit_last_stroke.enabled
            && !self.has_active_live_slider()
            && self.edit_last_stroke.active_curve_gesture.is_none()
        {
            return 0;
        }
        self.edit_last_stroke.enabled = false;
        self.edit_last_stroke.outline = None;
        self.cancel_active_live_slider();
        self.cancel_active_live_curve();
        self.engine.cancel_live_edit_preview(None);
        self.refresh_brush_settings();
        self.refresh_commands();
        regions::BRUSH | regions::COMMANDS
    }

    pub(super) fn toggle_edit_last_stroke(&mut self) -> GateResult<(u32, bool)> {
        if !self.state.command_available(CommandId::EditLastStroke) {
            return Err("Update last stroke is unavailable on this platform".into());
        }
        if self.edit_last_stroke.enabled {
            let regions = self.disable_edit_last_stroke();
            return Ok((regions, true));
        }
        if !self.brush_editable() {
            return Err(self
                .localization()
                .text(MessageId::BRUSH_SETTINGS_CHOOSE_BRUSH)
                .to_string()
                .into());
        }
        let mut extra = 0;
        if !self.edit_last_stroke_control_presented() {
            let opened = self.brush_settings_action(BrushSettingsAction::Open)?;
            extra |= opened.regions;
        }
        self.edit_last_stroke.enabled = true;
        self.brush_history.break_coalescing();
        self.arm_last_stroke_outline();
        self.maybe_report_too_long();
        self.refresh_brush_settings();
        self.refresh_commands();
        Ok((regions::BRUSH | regions::COMMANDS | extra, true))
    }

    pub(super) fn live_contact_metadata(&self, brush: &BrushSnapshot) -> LiveContactMetadata {
        LiveContactMetadata {
            preset_id: self.state.brush.preset,
            contact_generation: self.edit_last_stroke.contact_generation,
            primary_color_linear: brush.color_rgba_linear,
        }
    }

    pub(super) fn sync_live_contact_metadata(&mut self) {
        let meta = self.live_contact_metadata(self.engine.configured_brush());
        self.engine.set_live_contact(Some(meta));
    }

    pub(super) fn invalidate_live_edit_for_brush_change(&mut self) {
        self.edit_last_stroke.bump_contact_generation();
        self.engine
            .invalidate_live_edit_generation(self.edit_last_stroke.contact_generation);
    }

    pub(super) fn on_live_brush_switched(&mut self) {
        self.cancel_active_live_slider();
        self.cancel_active_live_curve();
        self.edit_last_stroke.outline = None;
        self.invalidate_live_edit_for_brush_change();
    }

    pub(super) fn on_live_brush_settings_and_curves_edited(
        &mut self,
        edits: Vec<(String, f32)>,
        second_tip_fallback: Option<layer_core::BrushTip>,
        reset_curve_keys: Vec<crate::BrushCurveKey>,
    ) {
        if edits.is_empty() && reset_curve_keys.is_empty() {
            return;
        }
        if !self.edit_last_stroke.enabled {
            self.invalidate_live_edit_for_brush_change();
            return;
        }
        let preset = self.state.brush.preset;
        if self.engine.live_edit_preset_id() != Some(preset) {
            return;
        }
        let base_preset = self.state.brush.base;
        let configured = self.engine.configured_brush();
        let resolved_curves = mapping_curves_from(configured);
        let synced_secondary = edits
            .iter()
            .any(|(id, _)| id == tool_settings::SECOND_COLOR_SOURCE)
            .then_some(configured.color_dynamics.secondary_color_rgba_linear);
        let synced_second_main_flow = configured.second_brush.as_ref().and_then(|s| s.main_flow);
        let own_overrides = if reset_curve_keys.iter().any(|k| !k.is_setting()) {
            self.tools.own_curve_keys(preset, &configured.mappings)
        } else {
            std::collections::BTreeSet::new()
        };
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = if edits.is_empty() {
                accepted.clone()
            } else {
                apply_setting_edits(
                    base_preset,
                    accepted,
                    &edits,
                    second_tip_fallback.as_ref(),
                    &resolved_curves,
                )?
            };
            if let Some(secondary) = synced_secondary {
                next.color_dynamics.secondary_color_rgba_linear = secondary;
            }
            if let Some(second) = next.second_brush.as_mut() {
                second.main_flow = synced_second_main_flow;
            }
            apply_matching_curves(&mut next, &reset_curve_keys, &own_overrides, &resolved_curves);
            Some(next)
        }));
        self.engine.settle_last_stroke(edit);
    }

    pub(super) fn on_live_brush_settings_edited(
        &mut self,
        edits: Vec<(String, f32)>,
        second_tip_fallback: Option<layer_core::BrushTip>,
    ) {
        self.on_live_brush_settings_and_curves_edited(edits, second_tip_fallback, Vec::new());
    }

    pub(super) fn on_live_brush_curve_edited(
        &mut self,
        key: crate::BrushCurveKey,
        points: Vec<[f32; 2]>,
        preview_only: bool,
        gesture_id: u64,
    ) {
        if !self.edit_last_stroke.enabled {
            if !preview_only {
                self.invalidate_live_edit_for_brush_change();
            }
            return;
        }
        let preset = self.state.brush.preset;
        if self.engine.live_edit_preset_id() != Some(preset) {
            return;
        }
        let own_overrides = match key {
            crate::BrushCurveKey::Input(_) => self.tools.own_curve_keys(preset, &self.engine.configured_brush().mappings),
            crate::BrushCurveKey::Setting(_) | crate::BrushCurveKey::Channel(_) => std::collections::BTreeSet::new(),
        };
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            let compiled = crate::tools::preview_curve_edit(&mut next, key, &points);
            if !next.mappings.is_empty() {
                let mut mappings = next.mappings.to_vec();
                for (index, mapping) in mappings.iter_mut().enumerate() {
                    let own = crate::BrushCurveKey::of_rule(&next.mappings, index);
                    let matched = match key {
                        crate::BrushCurveKey::Setting(_) => own == Some(key),
                        crate::BrushCurveKey::Channel(_) => false,
                        crate::BrushCurveKey::Input(input) => {
                            crate::PenInput::of(mapping.sensor) == input
                                && own.is_none_or(|k| !own_overrides.contains(&k))
                        }
                    };
                    if matched {
                        mapping.curve = compiled;
                    }
                }
                next.mappings = mappings.into();
            }
            Some(next)
        }));
        if preview_only {
            self.edit_last_stroke.outline = None;
            self.engine.preview_last_stroke(gesture_id, edit);
        } else {
            self.engine.settle_last_stroke(edit);
        }
    }

    pub(super) fn on_live_brush_curves_reset(&mut self, keys: Vec<crate::BrushCurveKey>) {
        self.on_live_brush_settings_and_curves_edited(Vec::new(), None, keys);
    }

    pub(super) fn on_live_brush_tip_edited(&mut self, target: TipTarget) {
        if !self.edit_last_stroke.enabled {
            self.invalidate_live_edit_for_brush_change();
            return;
        }
        if self.engine.live_edit_preset_id() != Some(self.state.brush.preset) {
            return;
        }
        let configured = self.engine.configured_brush();
        let primary_tip = configured.tip.clone();
        let second_tip = tool_settings::second_tip_image(configured).cloned();
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            match target {
                TipTarget::Primary => tool_settings::set_tip_image(&mut next, primary_tip),
                TipTarget::Second => {
                    if let Some(src) = second_tip {
                        tool_settings::set_second_tip_image(&mut next, src);
                    }
                }
            }
            Some(next)
        }));
        self.engine.settle_last_stroke(edit);
    }

    pub(super) fn on_live_brush_texture_edited(&mut self) {
        if !self.edit_last_stroke.enabled {
            self.invalidate_live_edit_for_brush_change();
            return;
        }
        if self.engine.live_edit_preset_id() != Some(self.state.brush.preset) {
            return;
        }
        let configured_grain = self.engine.configured_brush().grain.clone();
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            apply_grain_texture(&mut next.grain, configured_grain);
            Some(next)
        }));
        self.engine.settle_last_stroke(edit);
    }

    pub(super) fn on_live_brush_secondary_color_edited(&mut self) {
        if !self.edit_last_stroke.enabled {
            self.invalidate_live_edit_for_brush_change();
            return;
        }
        if self.engine.live_edit_preset_id() != Some(self.state.brush.preset) {
            return;
        }
        let secondary = self
            .engine
            .configured_brush()
            .color_dynamics
            .secondary_color_rgba_linear;
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            next.color_dynamics.secondary_color_rgba_linear = secondary;
            Some(next)
        }));
        self.engine.settle_last_stroke(edit);
    }

    pub(super) fn on_live_brush_replaced(&mut self) {
        self.cancel_active_live_slider();
        self.cancel_active_live_curve();
        if !self.edit_last_stroke.enabled {
            self.invalidate_live_edit_for_brush_change();
            return;
        }
        if self.engine.live_edit_preset_id() != Some(self.state.brush.preset) {
            return;
        }
        let replacement = self.engine.configured_brush().clone();
        self.engine
            .settle_last_stroke(LiveBrushEdit::replace(replacement));
    }

    pub(super) fn on_live_brush_values_step(&mut self, delta: Option<&crate::brush_library::BrushValuesDelta>) {
        self.cancel_active_live_slider();
        self.cancel_active_live_curve();
        if !self.edit_last_stroke.enabled {
            self.invalidate_live_edit_for_brush_change();
            return;
        }
        let preset = self.state.brush.preset;
        if self.engine.live_edit_preset_id() != Some(preset) {
            return;
        }
        let Some(delta) = delta else {
            let replacement = self.engine.configured_brush().clone();
            self.engine
                .settle_last_stroke(LiveBrushEdit::replace(replacement));
            return;
        };
        if delta.overrides.brush_type.is_some() || delta.overrides.is_empty() && !delta.recipe.is_empty() {
            let replacement = self.engine.configured_brush().clone();
            self.engine
                .settle_last_stroke(LiveBrushEdit::replace(replacement));
            return;
        }
        let configured = self.engine.configured_brush();
        let mut setting_keys = std::collections::BTreeSet::new();
        for key in delta.overrides.settings.keys() {
            setting_keys.insert(key.clone());
        }
        let mut edits = Vec::new();
        for key in setting_keys {
            let stored = tool_settings::stored(&key, configured).to_owned();
            if let Some(value) = tool_settings::value(configured, &stored) {
                edits.push((stored, value));
            }
        }
        let second_tip_fallback = edits
            .iter()
            .any(|(id, _)| id == "second_mode")
            .then(|| tool_settings::second_tip_image(configured).cloned())
            .flatten();
        let curve_keys: Vec<crate::BrushCurveKey> = delta
            .overrides
            .curves
            .keys()
            .copied()
            .collect();
        let tip_change = delta.overrides.tip.is_some()
            .then(|| configured.tip.clone());
        let second_tip_change = delta.overrides.second_tip.is_some()
            .then(|| tool_settings::second_tip_image(configured).cloned());
        let texture_change = delta.overrides.texture.is_some()
            .then(|| configured.grain.clone());
        let secondary_color_change = (!delta.overrides.colors.is_empty()
            || edits.iter().any(|(id, _)| id == tool_settings::SECOND_COLOR_SOURCE))
            .then_some(configured.color_dynamics.secondary_color_rgba_linear);
        let synced_second_main_flow = configured.second_brush.as_ref().and_then(|s| s.main_flow);
        let resolved_curves = mapping_curves_from(configured);
        let own_overrides = if curve_keys.iter().any(|k| !k.is_setting()) {
            self.tools.own_curve_keys(preset, &configured.mappings)
        } else {
            std::collections::BTreeSet::new()
        };
        let base_preset = self.state.brush.base;
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            if let Some(tip) = tip_change {
                tool_settings::set_tip_image(&mut next, tip);
            }
            if let Some(second_tip) = second_tip_change
                && let Some(src) = second_tip
            {
                tool_settings::set_second_tip_image(&mut next, src);
            }
            if let Some(grain) = texture_change {
                apply_grain_texture(&mut next.grain, grain);
            }
            if let Some(secondary) = secondary_color_change {
                next.color_dynamics.secondary_color_rgba_linear = secondary;
            }
            if !edits.is_empty() {
                next = apply_setting_edits(
                    base_preset,
                    &next,
                    &edits,
                    second_tip_fallback.as_ref(),
                    &resolved_curves,
                )?;
            }
            if let Some(second) = next.second_brush.as_mut() {
                second.main_flow = synced_second_main_flow;
            }
            apply_matching_curves(&mut next, &curve_keys, &own_overrides, &resolved_curves);
            Some(next)
        }));
        self.engine.settle_last_stroke(edit);
    }

    pub(super) fn cancel_active_live_curve(&mut self) -> bool {
        let had_drag = self.brush_settings.as_mut().is_some_and(|session| {
            let had = session.curve_drag.take().is_some();
            if had {
                session.curve_epoch = session.curve_epoch.wrapping_add(1);
            }
            had
        });
        let curve_gid = self.edit_last_stroke.active_curve_gesture.take();
        if !had_drag && curve_gid.is_none() {
            return false;
        }
        if let Some(gid) = curve_gid {
            self.engine.cancel_live_edit_preview(Some(gid));
        } else {
            self.engine.cancel_live_edit_preview(None);
        }
        let _ = self.reconfigure_active_brush();
        true
    }

    pub(crate) fn start_live_brush_edit(
        &mut self,
        preset: u32,
        stored_id: &str,
        before_value: f32,
        value: Option<f32>,
        effective_id: u64,
    ) -> Result<f32, String> {
        let mut latest_value = before_value;
        if let Some(v) = value {
            self.apply_transient_brush_setting(stored_id, v)?;
            latest_value = v;
        }
        self.edit_last_stroke.outline = None;
        if let Some(v) = value
            && (v - before_value).abs() > f32::EPSILON
            && self.engine.live_edit_preset_id() == Some(preset)
        {
            let base_preset = self.state.brush.base;
            let resolved_curves = mapping_curves_from(self.engine.configured_brush());
            let key = stored_id.to_owned();
            let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
                apply_setting_edits(base_preset, accepted, &[(key, v)], None, &resolved_curves)
            }));
            self.engine.preview_last_stroke(effective_id, edit);
        }
        self.refresh_tools();
        Ok(latest_value)
    }

    pub(crate) fn move_live_brush_edit(
        &mut self,
        preset: u32,
        stored_id: &str,
        value: f32,
        effective_id: u64,
    ) -> Result<(), String> {
        self.apply_transient_brush_setting(stored_id, value)?;
        if self.engine.live_edit_preset_id() == Some(preset) {
            let base_preset = self.state.brush.base;
            let resolved_curves = mapping_curves_from(self.engine.configured_brush());
            let key = stored_id.to_owned();
            let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
                apply_setting_edits(base_preset, accepted, &[(key, value)], None, &resolved_curves)
            }));
            self.engine.preview_last_stroke(effective_id, edit);
        }
        self.refresh_tools();
        Ok(())
    }

    pub(crate) fn finish_live_brush_edit(
        &mut self,
        preset: u32,
        stored_id: String,
        before_value: f32,
        final_value: f32,
        before_values: crate::brush_settings::BrushValues,
        effective_id: u64,
    ) -> GateResult<UiChange> {
        self.check_session_gate()?;
        tool_settings::edit(
            self.engine.configured_brush(),
            &stored_id,
            final_value,
            &self.state.localization,
        )?;
        let space = self.engine.document().composition().color.space;
        self.try_mutate_session(|m| {
            m.tools
                .set_override(preset, &stored_id, final_value, m.localization)
        })?;
        let mut brush = self.tools.brush_in(preset, space)?;
        self.prepare_brush_tips(&mut brush, true)?;
        self.state.brush.diameter = brush.diameter;
        self.state.brush.opacity = brush.opacity;
        self.engine.set_brush(brush).map_err(error)?;
        if self.brush_settings.is_some() {
            let after_values = self.tools.values(preset);
            let brush_title = self
                .tools
                .label(preset, &self.state.localization)
                .unwrap_or_default();
            let setting_label = tool_settings::label_for(&stored_id, &self.state.localization)
                .unwrap_or_else(|| Arc::from(stored_id.as_str()));
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("name", brush_title.as_ref());
            args.set("setting", setting_label.as_ref());
            let label = self
                .state
                .localization
                .format(MessageId::BRUSH_LIBRARY_STEP_SETTING, &args);
            if let Some(step_id) = self.brush_history.record_values_step_with_working(
                preset,
                before_values,
                after_values,
                label,
                true,
            ) {
                self.retire_brush_notice_unless(step_id);
            }
            if let Some(session) = self.brush_settings.as_mut() {
                session.undo_focus = true;
            }
        }
        self.apply_brush()?;
        if (final_value - before_value).abs() > f32::EPSILON
            || self.engine.live_edit_preview_active()
        {
            if self.engine.live_edit_preset_id() == Some(preset) {
                let base_preset = self.state.brush.base;
                let resolved_curves = mapping_curves_from(self.engine.configured_brush());
                let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
                    apply_setting_edits(
                        base_preset,
                        accepted,
                        &[(stored_id, final_value)],
                        None,
                        &resolved_curves,
                    )
                }));
                self.engine.settle_last_stroke(edit);
            }
        } else {
            self.engine.cancel_live_edit_preview(Some(effective_id));
        }
        self.refresh_brush_settings();
        Ok(self.changed(regions::BRUSH | regions::COMMANDS, true))
    }

    pub(crate) fn cancel_live_brush_edit(&mut self, preset: u32, effective_id: u64) {
        if self.state.brush.preset == preset
            && let Ok(mut brush) = self
                .tools
                .brush_in(preset, self.engine.document().composition().color.space)
        {
            let _ = self.prepare_brush_tips(&mut brush, true);
            self.state.brush.diameter = brush.diameter;
            self.state.brush.opacity = brush.opacity;
            let _ = self.engine.set_brush(brush);
            let _ = self.apply_brush_inner(false);
        }
        self.engine.cancel_live_edit_preview(Some(effective_id));
    }

    pub(super) fn cancel_active_live_slider(&mut self) -> bool {
        if self.has_active_live_slider() {
            let _ = self.cancel_active_setting_edit();
            return true;
        }
        false
    }

    fn preference_setting(&self, id: &str) -> Option<f32> {
        let settings = &self.state.settings;
        match id {
            "drying_time" => Some(settings.watercolor_drying.seconds()),
            rulers::GUIDE_OPACITY => Some(settings.guide_look.opacity),
            rulers::GUIDE_THICKNESS => Some(settings.guide_look.thickness),
            rulers::GUIDE_LINES => Some(f32::from(settings.guide_look.lines)),
            _ => None,
        }
    }

    pub(super) fn cancel_active_tool_slider(&mut self) -> bool {
        if self.controls.active_setting.as_ref().is_some_and(|e| {
            matches!(e.kind, SettingEditKind::Setting { brush_preset: None, .. })
                && self.preference_setting(&e.setting_id).is_none()
        }) {
            let _ = self.cancel_active_setting_edit();
            return true;
        }
        false
    }

    fn shown_setting_value(&self, id: &str) -> Option<f32> {
        self.state.tool_settings.iter().find(|s| s.id == id).map(|s| s.value).or_else(|| self.bound_setting(id).map(|s| s.value))
    }

    pub(super) fn drop_held_controls(&mut self) -> bool {
        let held = self.controls.active_setting.as_ref().and_then(|edit| match edit.kind {
            SettingEditKind::LiveBrush { before_value, latest_value, .. } => Some((before_value, latest_value)),
            SettingEditKind::Setting { brush_preset: None, before_value, .. } if self.preference_setting(&edit.setting_id).is_none() => {
                Some((before_value, self.shown_setting_value(&edit.setting_id)?))
            }
            _ => None,
        });
        match held {
            Some((before, value)) if value != before => {
                if let Ok(released) = self.step_setting_edit(true, Some(value)) { self.defer_publication(released); }
            }
            Some(_) => {
                let regions = self.cancel_active_setting_edit();
                self.defer_publication(UiChange { regions, ..Default::default() });
            }
            None => {}
        }
        self.drop_held_curve();
        !self.engine.live_edit_settle_pending()
    }

    fn drop_held_curve(&mut self) {
        let moved = self.brush_settings.as_mut().and_then(|session| {
            let drag = session.curve_drag.take_if(|drag| drag.moved)?;
            session.curve_epoch = session.curve_epoch.wrapping_add(1);
            Some(drag)
        });
        if let Some(drag) = moved {
            let _ = self.commit_brush_curve(drag.preset, drag.key, drag.live_points);
            self.refresh_brush_settings();
        } else {
            self.cancel_active_live_curve();
        }
    }

    pub(crate) fn dispatch_tool_setting_contact(&mut self, id: String, phase: ContactPhase, value: Option<f32>, gesture_id: u64) -> GateResult<UiChange> {
        let legacy_zero = gesture_id == 0;
        let cid = if legacy_zero { ContactId::new(u64::MAX, std::num::NonZeroU64::MIN) } else { ContactId::new(u64::MAX - (gesture_id >> 56), std::num::NonZeroU64::new(gesture_id).unwrap()) };
        let matches = |e: &ActiveSettingEdit| e.setting_id == id && if legacy_zero { e.legacy_zero } else { !e.legacy_zero && e.id == cid };
        match phase {
            ContactPhase::Down => {
                if !legacy_zero && !self.controls.serial_acceptable(cid) { return Ok(UiChange::default()); }
                if id != "liquify_amount" && !self.tool_setting_offered(&id) && self.bound_setting(&id).is_none() {
                    return Err("This setting is not used by the selected tool".into());
                }
                if !legacy_zero { self.controls.record_contact(cid); }
                self.begin_setting_edit(ControlSurface::Toolbar, id, cid, value, legacy_zero, crate::control_offers::BarTap::default())
            }
            ContactPhase::Move => {
                if self.controls.active_setting.as_ref().is_some_and(matches) { return self.step_setting_edit(false, value); }
                if legacy_zero && id != "liquify_amount" && value.is_some() { return self.dispatch_tool_setting_contact(id, ContactPhase::Down, value, 0); }
                Ok(UiChange::default())
            }
            ContactPhase::Up => {
                if self.controls.active_setting.as_ref().is_some_and(matches) { return self.step_setting_edit(true, value); }
                if legacy_zero && id != "liquify_amount" && let Some(v) = value { return Ok(self.dispatch(UiAction::SetToolSetting { id, value: v })?); }
                Ok(UiChange::default())
            }
            ContactPhase::Cancel => {
                if self.controls.active_setting.as_ref().is_some_and(matches) {
                    let r = self.cancel_active_setting_edit();
                    return Ok(if r != 0 { self.changed(r, true) } else { UiChange::default() });
                }
                if legacy_zero && self.controls.active_setting.is_none() && id != "liquify_amount" && let Some(v) = value {
                    return Ok(self.dispatch(UiAction::SetToolSetting { id, value: v })?);
                }
                Ok(UiChange::default())
            }
        }
    }

    pub(crate) fn begin_setting_edit(&mut self, surface: ControlSurface, setting_id: String, id: ContactId, initial_value: Option<f32>, legacy_zero: bool, tap: crate::control_offers::BarTap) -> GateResult<UiChange> {
        let _ = self.cancel_active_setting_edit();
        let before = self.shown_setting_value(&setting_id);
        let (kind, mut change) = if setting_id == "size" && (self.letters.open() || self.letters.size_scrub_active() || self.selected_vector_outline_width().is_some() || self.vector_moves.width_scrub.is_some()) {
            let gid = self.edit_last_stroke.alloc_gesture_id();
            let (r, wake) = self.edit_selected_vector_width(initial_value, Some(ContactPhase::Down), gid)?.unwrap_or((regions::BRUSH, false));
            (SettingEditKind::VectorWidth { engine_gesture_id: gid }, self.changed(r, wake))
        } else if setting_id == "liquify_amount" {
            self.liquify_contact(ContactPhase::Down)?;
            (SettingEditKind::Liquify, self.changed(regions::BRUSH | regions::COMMANDS, true))
        } else {
            let non_brush = brush_settings::special_setting_default(&setting_id).is_some()
                || setting_id.starts_with("tonal_") || setting_id.starts_with("selection_")
                || setting_id.starts_with("transform_") || setting_id.starts_with("figure_") || setting_id.starts_with("crop_")
                || (self.layer_interaction.tool.region().is_some() && setting_id != "opacity")
                || !self.brush_editable();
            if !non_brush && self.edit_last_stroke.enabled {
                let preset = self.state.brush.preset;
                let stored_id = tool_settings::stored(&setting_id, self.engine.configured_brush()).to_owned();
                let before_value = tool_settings::value(self.engine.configured_brush(), &stored_id).ok_or("This setting is not used by the selected tool")?;
                let gid = self.edit_last_stroke.alloc_gesture_id();
                let before_values = Box::new(self.tools.values(preset));
                let latest_value = self.start_live_brush_edit(preset, &stored_id, before_value, initial_value, gid)?;
                (SettingEditKind::LiveBrush { preset, stored_id, before_value, latest_value, before_values, engine_gesture_id: gid }, self.changed(regions::BRUSH, true))
            } else {
                let brush_preset = (!non_brush).then_some((self.state.brush.preset, self.is_erasing()));
                let stored_id = (!non_brush)
                    .then(|| tool_settings::stored(&setting_id, self.engine.configured_brush()).to_owned());
                let before_value = stored_id
                    .as_deref()
                    .and_then(|id| tool_settings::value(self.engine.configured_brush(), id))
                    .or(before).unwrap_or(0.0);
                let change = match initial_value {
                    Some(v) => {
                        let (mut r, wake, _) = self.apply_tool_setting(setting_id.clone(), v, false)?;
                        if brush_preset.is_some() && self.refresh_commands() { r |= regions::COMMANDS; }
                        if r != 0 || wake { self.changed(r, wake) } else { UiChange::default() }
                    }
                    None => UiChange::default(),
                };
                (SettingEditKind::Setting { brush_preset, stored_id, before_value }, change)
            }
        };
        if surface == ControlSurface::PhoneRails && let Some(before) = before {
            let control = if self.resolve_slider_field(ToolbarNumericBinding::BrushSize).is_some_and(|f| f.id == setting_id) {
                ToolbarControl::BrushSizeSlider
            } else {
                ToolbarControl::BrushStrengthSlider
            };
            self.state.phone.slider = Some((control, before, self.state.toolbar_context()));
            if change.regions == 0 { change = self.changed(regions::BRUSH, false); }
        }
        let refresh_step = self.is_step_setting(&setting_id);
        self.controls.active_setting = Some(ActiveSettingEdit { id, legacy_zero, surface, setting_id, tap, kind });
        if refresh_step && self.refresh_commands() {
            change = change.merged(self.changed(regions::COMMANDS, false));
        }
        Ok(change)
    }

    pub(crate) fn step_setting_edit(&mut self, finish: bool, value: Option<f32>) -> GateResult<UiChange> {
        if !finish {
            let Some(v) = value else { return Ok(UiChange::default()); };
            let setting_id = self.controls.active_setting.as_ref().unwrap().setting_id.clone();
            return match &mut self.controls.active_setting.as_mut().unwrap().kind {
                SettingEditKind::VectorWidth { engine_gesture_id } => {
                    let gid = *engine_gesture_id;
                    let (r, wake) = self.edit_selected_vector_width(Some(v), Some(ContactPhase::Move), gid)?.unwrap_or((0, false));
                    Ok(self.changed(r, wake))
                }
                SettingEditKind::Liquify => {
                    if !self.liquify_preview_active() { return Ok(UiChange::default()); }
                    self.adjust_liquify(v)?;
                    Ok(self.changed(regions::BRUSH, true))
                }
                SettingEditKind::LiveBrush { preset, stored_id, latest_value, engine_gesture_id, .. } => {
                    *latest_value = v;
                    let (preset, stored_id, gid) = (*preset, stored_id.clone(), *engine_gesture_id);
                    self.move_live_brush_edit(preset, &stored_id, v, gid)?;
                    Ok(self.changed(regions::BRUSH, true))
                }
                SettingEditKind::Setting { brush_preset, .. } => {
                    let is_brush = brush_preset.is_some();
                    let is_step = self.is_step_setting(&setting_id);
                    let (mut r, wake, _) = self.apply_tool_setting(setting_id, v, false)?;
                    if (is_brush || is_step) && self.refresh_commands() { r |= regions::COMMANDS; }
                    Ok(if r != 0 || wake { self.changed(r, wake) } else { UiChange::default() })
                }
            };
        }
        let Some(edit) = self.controls.active_setting.take() else { return Ok(UiChange::default()); };
        let cleared_rail = edit.surface == ControlSurface::PhoneRails && self.state.phone.slider.take().is_some();
        match edit.kind {
            SettingEditKind::VectorWidth { engine_gesture_id } => {
                let (r, wake) = self.edit_selected_vector_width(value, Some(ContactPhase::Up), engine_gesture_id)?.unwrap_or((regions::BRUSH, false));
                Ok(self.changed(r, wake))
            }
            SettingEditKind::Liquify => {
                if !self.liquify_preview_active() {
                    return Ok(if cleared_rail { self.changed(regions::BRUSH, false) } else { UiChange::default() });
                }
                if let Some(v) = value { self.adjust_liquify(v)?; }
                self.liquify_contact(ContactPhase::Up)?;
                Ok(self.changed(regions::BRUSH | regions::COMMANDS | regions::DOCUMENT, true))
            }
            SettingEditKind::LiveBrush { preset, stored_id, before_value, latest_value, before_values, engine_gesture_id } => {
                self.finish_live_brush_edit(preset, stored_id, before_value, value.unwrap_or(latest_value), *before_values, engine_gesture_id)
            }
            SettingEditKind::Setting { brush_preset, before_value, .. } => {
                let preference = self.preference_setting(&edit.setting_id);
                match value {
                    Some(v) => {
                        let is_step = self.is_step_setting(&edit.setting_id);
                        let (mut r, wake, save) = match self.apply_tool_setting(edit.setting_id, v, true) {
                            Ok(applied) => applied,
                            Err(err) => {
                                if is_step { let _ = self.restore_step_cursor(); }
                                return Err(err);
                            }
                        };
                        if save || preference.is_some_and(|value| value != before_value) {
                            self.request_settings_save()?;
                            r |= regions::HOST | regions::SETTINGS;
                        }
                        if brush_preset.is_some() && self.refresh_commands() { r |= regions::COMMANDS; }
                        Ok(self.changed(r, wake))
                    }
                    None if brush_preset.is_some() && self.brush_settings.is_some() => {
                        let preset = self.state.brush.preset;
                        self.observe_brush_values(preset);
                        self.refresh_brush_settings();
                        let r = regions::BRUSH | if self.refresh_commands() { regions::COMMANDS } else { 0 };
                        Ok(self.changed(r, false))
                    }
                    None if self.commit_ruler_preview(false)? => {
                        self.refresh_tools();
                        Ok(self.changed(regions::BRUSH | regions::DOCUMENT, true))
                    }
                    None => {
                        if preference.is_some_and(|value| value != before_value) {
                            self.request_settings_save()?;
                            return Ok(self.changed(regions::BRUSH | regions::HOST | regions::SETTINGS, false));
                        }
                        Ok(if cleared_rail { self.changed(regions::BRUSH, false) } else { UiChange::default() })
                    }
                }
            }
        }
    }

    pub(crate) fn cancel_active_setting_edit(&mut self) -> u32 {
        let Some(edit) = self.controls.active_setting.take() else { return 0; };
        if edit.surface == ControlSurface::PhoneRails { self.state.phone.slider = None; }
        match edit.kind {
            SettingEditKind::VectorWidth { engine_gesture_id } => {
                if self.cancel_vector_width_scrub_for(engine_gesture_id) { regions::BRUSH | regions::DOCUMENT } else { regions::BRUSH }
            }
            SettingEditKind::Liquify => { let _ = self.liquify_contact(ContactPhase::Cancel); regions::BRUSH | regions::COMMANDS }
            SettingEditKind::LiveBrush { preset, engine_gesture_id, .. } => {
                self.cancel_live_brush_edit(preset, engine_gesture_id);
                self.refresh_brush_settings();
                regions::BRUSH
            }
            SettingEditKind::Setting { brush_preset: Some((preset, erasing)), stored_id, before_value } => {
                if let Some(stored_id) = stored_id {
                    let _ = self.try_mutate_session(|m| {
                        m.tools.set_override_for(preset, &stored_id, before_value, erasing, m.localization)
                    });
                    if self.state.brush.preset == preset && self.is_erasing() == erasing {
                        let space = self.engine.document().composition().color.space;
                        if let Ok(mut brush) = self.tools.brush_in_for(preset, space, erasing) {
                            let _ = self.prepare_brush_tips(&mut brush, true);
                            self.state.brush.diameter = brush.diameter;
                            self.state.brush.opacity = brush.opacity;
                            let _ = self.engine.set_brush(brush);
                            let _ = self.apply_brush();
                        }
                        self.refresh_brush_settings();
                    }
                }
                regions::BRUSH
            }
            SettingEditKind::Setting { brush_preset: None, before_value, .. } => {
                let preference = self.preference_setting(&edit.setting_id);
                if self.is_step_setting(&edit.setting_id) {
                    if self.refining_edge() { let _ = self.apply_tool_setting(edit.setting_id, before_value, false); } else { let _ = self.restore_step_cursor(); }
                    let mut r = regions::BRUSH | regions::DOCUMENT;
                    if self.refresh_commands() { r |= regions::COMMANDS; }
                    r
                } else if self.cancel_ruler_preview() {
                    regions::BRUSH | regions::DOCUMENT
                } else {
                    let _ = self.apply_tool_setting(edit.setting_id, before_value, false);
                    regions::BRUSH | regions::DOCUMENT | if preference.is_some() { regions::SETTINGS } else { 0 }
                }
            }
        }
    }

    fn apply_transient_brush_setting(&mut self, stored_id: &str, value: f32) -> Result<(), String> {
        let next = tool_settings::edit(
            self.engine.configured_brush(),
            stored_id,
            value,
            &self.state.localization,
        )?;
        let mut settled = tool_settings::settled(self.state.brush.base, next);
        self.tools.apply_resolved_curves(self.state.brush.preset, &mut settled);
        self.prepare_brush_tips(&mut settled, true)?;
        self.state.brush.diameter = settled.diameter;
        self.state.brush.opacity = settled.opacity;
        self.engine.set_brush(settled).map_err(error)?;
        let state = &self.state.brush;
        let mut brush = self.engine.configured_brush().clone();
        brush.diameter = state.diameter;
        brush.opacity = state.opacity;
        let tool = stroke_paint(
            state.tool,
            &self.state.colors,
            self.engine.document().composition().color.space,
            &mut brush,
        )?;
        let paint_color = self.state.colors.primary_for(&brush);
        self.engine.set_brush(brush).map_err(error)?;
        self.engine.set_paint_color(paint_color);
        self.engine.set_tool(tool);
        Ok(())
    }

    pub(super) fn last_stroke_outline_deadline(&self) -> Option<u64> {
        self.edit_last_stroke.outline.map(|o| o.deadline_ns)
    }

    pub(super) fn arm_last_stroke_outline(&mut self) {
        if !self.edit_last_stroke.enabled || self.has_active_live_slider() {
            return;
        }
        let Some((target_generation, target)) = self.engine.live_edit_target() else {
            self.edit_last_stroke.outline = None;
            return;
        };
        let visible_bounds = match self.engine.live_edit_status() {
            LiveEditStatus::Ready { visible_bounds }
            | LiveEditStatus::FallbackOnRelease { visible_bounds } => visible_bounds,
            _ => Rect::EMPTY,
        };
        if visible_bounds.is_empty() {
            self.edit_last_stroke.outline = None;
            return;
        }
        let now_ns = self.frame_clock.map_or(0, |(ns, _)| ns);
        self.edit_last_stroke.last_outlined_generation = Some(target_generation);
        self.edit_last_stroke.outline = Some(LastStrokeOutline {
            target_generation,
            target,
            bounds: visible_bounds,
            deadline_ns: now_ns.saturating_add(LAST_STROKE_OUTLINE_DURATION_NS),
        });
    }

    pub(super) fn maybe_report_too_long(&mut self) -> bool {
        let Some(gen_id) = self.engine.live_edit_too_long_generation() else {
            self.edit_last_stroke.reported_too_long_generation = None;
            return false;
        };
        if !self.edit_last_stroke.enabled
            || self.edit_last_stroke.reported_too_long_generation == Some(gen_id)
        {
            return false;
        }
        self.edit_last_stroke.reported_too_long_generation = Some(gen_id);
        let text = live_notice_message(LiveEditNotice::TooLong, self.localization());
        self.notify(text);
        true
    }

    pub fn take_live_edit_dab_job(&mut self) -> Option<layer_engine::LiveEditDabJob> {
        self.engine.take_live_edit_dab_job()
    }

    pub fn complete_live_edit_dab_job(
        &mut self,
        job_id: u64,
        output: layer_engine::LiveEditDabOutput,
        now_ns: u64,
    ) -> UiChange {
        if !self.engine.complete_live_edit_dab_job(job_id, output) {
            return UiChange::default();
        }
        let regions = self.poll_edit_last_stroke_frame(now_ns);
        let needs_present = self.engine.live_edit_work_pending();
        if regions != 0 || needs_present {
            self.changed(regions, needs_present)
        } else {
            UiChange::default()
        }
    }

    pub(super) fn poll_edit_last_stroke_frame(&mut self, now_ns: u64) -> u32 {
        let mut changed = 0;
        let notices = self.engine.take_live_edit_notices();
        if !notices.is_empty() {
            for notice in notices {
                let text = live_notice_message(notice, self.localization());
                self.notify(text);
            }
            changed |= regions::BRUSH;
        }
        if self.maybe_report_too_long() {
            changed |= regions::BRUSH;
        }
        if let Some(outline) = self.edit_last_stroke.outline {
            let valid_target = self
                .engine
                .live_edit_target()
                .is_some_and(|(gen_id, _)| gen_id == outline.target_generation);
            if !self.edit_last_stroke.enabled
                || self.has_active_live_slider()
                || !valid_target
                || (outline.deadline_ns > 0 && now_ns >= outline.deadline_ns)
            {
                self.edit_last_stroke.outline = None;
                changed |= regions::BRUSH;
            }
        }
        if self.edit_last_stroke.enabled
            && !self.has_active_live_slider()
            && let Some((target_generation, target)) = self.engine.live_edit_target()
            && self.edit_last_stroke.last_outlined_generation != Some(target_generation)
        {
            let visible_bounds = match self.engine.live_edit_status() {
                LiveEditStatus::Ready { visible_bounds }
                | LiveEditStatus::FallbackOnRelease { visible_bounds } => visible_bounds,
                _ => Rect::EMPTY,
            };
            self.edit_last_stroke.last_outlined_generation = Some(target_generation);
            if !visible_bounds.is_empty() {
                self.edit_last_stroke.outline = Some(LastStrokeOutline {
                    target_generation,
                    target,
                    bounds: visible_bounds,
                    deadline_ns: now_ns.saturating_add(LAST_STROKE_OUTLINE_DURATION_NS),
                });
                changed |= regions::BRUSH;
            }
        }
        if self.edit_last_stroke.enabled && self.state.brush_settings.is_some() {
            let next_bar = self.edit_last_stroke_bar();
            if let Some(view) = self.state.brush_settings.as_mut()
                && view.edit_last_stroke.as_ref() != Some(&next_bar)
                && view.edit_last_stroke.is_some()
            {
                view.edit_last_stroke = Some(next_bar);
                changed |= regions::BRUSH;
            }
        }
        changed
    }

    pub(super) fn append_last_stroke_overlay(&self, segments: &mut Vec<layer_render::CursorSegment>) {
        if !self.edit_last_stroke.enabled || self.has_active_live_slider() {
            return;
        }
        let Some(outline) = self.edit_last_stroke.outline else {
            return;
        };
        if outline.bounds.is_empty() {
            return;
        }
        let offset = layer_core::offsets::point(self.engine.document().target_offset(outline.target));
        let b = outline.bounds;
        let corners = [
            Point { x: b.min.x + offset.x, y: b.min.y + offset.y },
            Point { x: b.max.x + offset.x, y: b.min.y + offset.y },
            Point { x: b.max.x + offset.x, y: b.max.y + offset.y },
            Point { x: b.min.x + offset.x, y: b.max.y + offset.y },
        ];
        let transform = self.document_to_logical();
        let mut distance = 0.0;
        for index in 0..4 {
            let from = transform(corners[index]);
            let to = transform(corners[(index + 1) % 4]);
            segments.push(layer_render::CursorSegment {
                from,
                to,
                distance,
                marker: 0.0,
                scale: 1.0,
            });
            distance += (to[0] - from[0]).hypot(to[1] - from[1]);
        }
    }

    fn configured_brush_live_editable(&self) -> bool {
        let doc = self.engine.document();
        let Ok(target) = doc.try_drawing_target() else {
            return false;
        };
        let brush = self.engine.configured_brush();
        layer_engine::is_live_edit_eligible(
            brush,
            self.selected_stroke_tool(),
            Some(target),
        )
    }

    pub(super) fn edit_last_stroke_bar(&self) -> EditLastStrokeBar {
        let l = &self.state.localization;
        let label = l.text(MessageId::COMMAND_EDIT_LAST_STROKE);
        if !self.edit_last_stroke.enabled {
            return EditLastStrokeBar {
                active: false,
                label,
                status: None,
            };
        }
        let status = match self.engine.live_edit_status() {
            LiveEditStatus::NoStroke => (!self.configured_brush_live_editable()).then(|| {
                let brush_name = self.tools.label(self.state.brush.preset, l).unwrap_or_default();
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("brush", brush_name.as_ref());
                Arc::from(l.format(MessageId::BRUSH_EDIT_LAST_STROKE_NOT_AVAILABLE, &args))
            }),
            LiveEditStatus::TooLong => Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_TOO_LONG)),
            LiveEditStatus::FallbackOnRelease { .. } => {
                Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_UPDATES_ON_RELEASE))
            }
            LiveEditStatus::PendingPublication | LiveEditStatus::Ready { .. } => None,
        };
        EditLastStrokeBar {
            active: true,
            label,
            status,
        }
    }
}
