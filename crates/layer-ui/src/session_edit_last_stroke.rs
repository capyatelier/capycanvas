use std::sync::Arc;

use layer_core::{BrushSnapshot, Point, Rect, SourceTarget};
use layer_engine::{LiveBrushEdit, LiveContactMetadata, LiveEditNotice, LiveEditStatus};

use super::*;
use crate::brush_settings::{BrushSettingsAction, EditLastStrokeBar, TipTarget};
use crate::camera::{MAX_ZOOM, MIN_ZOOM};

const LAST_STROKE_OUTLINE_DURATION_NS: u64 = 450_000_000;
const SESSION_GESTURE_PREFIX: u64 = 0x01 << 56;
const RETIRED_GESTURES_CAP: usize = 64;

type ResolvedMappingCurve = (
    layer_core::BrushTarget,
    layer_core::BrushSensor,
    layer_core::BrushCurve,
);

pub(super) struct LiveSliderGesture {
    pub gesture_id: u64,
    pub legacy_zero: bool,
    pub stored_id: String,
    pub preset: u32,
    pub before_value: f32,
    pub latest_value: f32,
    pub before_values: crate::brush_settings::BrushValues,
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
    pub active_gesture: Option<LiveSliderGesture>,
    pub active_curve_gesture: Option<u64>,
    pub phone_slider_gesture: u64,
    pub retired_gestures: std::collections::VecDeque<u64>,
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

    pub fn retire_gesture(&mut self, gesture_id: u64) {
        if gesture_id == 0 || self.retired_gestures.contains(&gesture_id) {
            return;
        }
        if self.retired_gestures.len() == RETIRED_GESTURES_CAP {
            self.retired_gestures.pop_front();
        }
        self.retired_gestures.push_back(gesture_id);
    }

    pub fn is_retired(&self, gesture_id: u64) -> bool {
        gesture_id != 0 && self.retired_gestures.contains(&gesture_id)
    }

    pub fn bump_contact_generation(&mut self) {
        self.contact_generation = self.contact_generation.wrapping_add(1);
    }
}

fn mapping_curves_from(brush: &BrushSnapshot) -> Vec<ResolvedMappingCurve> {
    brush
        .mappings
        .iter()
        .map(|m| (m.target, m.sensor, m.curve))
        .collect()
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
    for mapping in &mut mappings {
        let own = crate::BrushCurveKey::of_mapping(mapping);
        let matched = keys.iter().any(|&key| match key {
            crate::BrushCurveKey::Setting(_) => own == Some(key),
            crate::BrushCurveKey::Input(input) => {
                crate::PenInput::of(mapping.sensor) == input
                    && own.is_none_or(|k| !own_overrides.contains(&k))
            }
        });
        if matched
            && let Some((_, _, curve)) = resolved_curves
                .iter()
                .find(|(t, s, _)| *t == mapping.target && *s == mapping.sensor)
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
    for (id, value) in edits {
        let key = tool_settings::stored(id, &next).to_owned();
        next = tool_settings::edit_value(&next, &key, *value).ok()?;
        if key == "second_mode"
            && let Some(tip) = second_tip_fallback
            && let Some(second) = next.second_tip.as_mut()
            && second.tip.assets().is_empty()
        {
            second.tip = tip.clone();
        }
    }
    let mut settled = tool_settings::settled(base_preset, next);
    if !resolved_curves.is_empty() && !settled.mappings.is_empty() {
        let mut mappings = settled.mappings.to_vec();
        let mut changed = false;
        for mapping in &mut mappings {
            if !existed.contains(&(mapping.target, mapping.sensor))
                && let Some((_, _, curve)) = resolved_curves
                    .iter()
                    .find(|(t, s, _)| *t == mapping.target && *s == mapping.sensor)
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

fn rect_intersection(a: Bounds, b: Bounds) -> Bounds {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x + a.width).min(b.x + b.width);
    let y1 = (a.y + a.height).min(b.y + b.height);
    Bounds {
        x: x0,
        y: y0,
        width: (x1 - x0).max(0.0),
        height: (y1 - y0).max(0.0),
    }
}

fn free_rects_outside(area: Bounds, obstacle: Bounds) -> [Bounds; 4] {
    let a_right = area.x + area.width;
    let a_bottom = area.y + area.height;
    let o_right = obstacle.x + obstacle.width;
    let o_bottom = obstacle.y + obstacle.height;
    let left = Bounds {
        x: area.x,
        y: area.y,
        width: (obstacle.x - area.x).clamp(0.0, area.width),
        height: area.height,
    };
    let right_x = o_right.clamp(area.x, a_right);
    let right = Bounds {
        x: right_x,
        y: area.y,
        width: (a_right - right_x).max(0.0),
        height: area.height,
    };
    let top = Bounds {
        x: area.x,
        y: area.y,
        width: area.width,
        height: (obstacle.y - area.y).clamp(0.0, area.height),
    };
    let bottom_y = o_bottom.clamp(area.y, a_bottom);
    let bottom = Bounds {
        x: area.x,
        y: bottom_y,
        width: area.width,
        height: (a_bottom - bottom_y).max(0.0),
    };
    [left, right, top, bottom]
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
        let zen = self.state.workspace.zen_mode;
        let docked = layout.active_panel(panel) == Some(panel)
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

    pub(super) fn disable_edit_last_stroke(&mut self) -> u32 {
        if !self.edit_last_stroke.enabled
            && self.edit_last_stroke.active_gesture.is_none()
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
            return Err("Edit last stroke is unavailable on this platform".into());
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
            secondary_color_linear: brush
                .contact
                .and_then(|c| c.bristles)
                .map_or(brush.color_dynamics.secondary_color_rgba_linear, |b| b.streak_rgba_linear),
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
        let resolved_curves = mapping_curves_from(self.engine.configured_brush());
        let own_overrides = if reset_curve_keys.iter().any(|k| !k.is_setting()) {
            self.tools.own_curve_override_keys(preset)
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
        let compiled = crate::brush_settings::compile_brush_curve(&points);
        let own_overrides = match key {
            crate::BrushCurveKey::Input(_) => self.tools.own_curve_override_keys(preset),
            crate::BrushCurveKey::Setting(_) => std::collections::BTreeSet::new(),
        };
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            if !next.mappings.is_empty() {
                let mut mappings = next.mappings.to_vec();
                for mapping in &mut mappings {
                    let own = crate::BrushCurveKey::of_mapping(mapping);
                    let matched = match key {
                        crate::BrushCurveKey::Setting(_) => own == Some(key),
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
        let second_tip = configured.second_tip.as_ref().map(|s| s.tip.clone());
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            match target {
                TipTarget::Primary => next.tip = primary_tip,
                TipTarget::Second => {
                    if let (Some(dst), Some(src)) = (next.second_tip.as_mut(), second_tip) {
                        dst.tip = src;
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
        if delta.overrides.brush_type.is_some() || delta.baseline.brush_type.is_some() {
            let replacement = self.engine.configured_brush().clone();
            self.engine
                .settle_last_stroke(LiveBrushEdit::replace(replacement));
            return;
        }
        let configured = self.engine.configured_brush();
        let mut setting_keys = std::collections::BTreeSet::new();
        for key in delta.overrides.settings.keys().chain(delta.baseline.settings.keys()) {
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
            .then(|| configured.second_tip.as_ref().map(|s| s.tip.clone()))
            .flatten();
        let curve_keys: Vec<crate::BrushCurveKey> = delta
            .overrides
            .curves
            .keys()
            .chain(delta.baseline.curves.keys())
            .copied()
            .collect();
        let tip_change = (delta.overrides.tip.is_some() || delta.baseline.tip.is_some())
            .then(|| configured.tip.clone());
        let second_tip_change = (delta.overrides.second_tip.is_some() || delta.baseline.second_tip.is_some())
            .then(|| configured.second_tip.clone());
        let texture_change = (delta.overrides.texture.is_some() || delta.baseline.texture.is_some())
            .then(|| configured.grain.clone());
        let secondary_color_change = (!delta.overrides.colors.is_empty() || !delta.baseline.colors.is_empty())
            .then_some(configured.color_dynamics.secondary_color_rgba_linear);
        let resolved_curves = mapping_curves_from(configured);
        let own_overrides = if curve_keys.iter().any(|k| !k.is_setting()) {
            self.tools.own_curve_override_keys(preset)
        } else {
            std::collections::BTreeSet::new()
        };
        let base_preset = self.state.brush.base;
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            if let Some(tip) = tip_change {
                next.tip = tip;
            }
            if let Some(second_tip) = second_tip_change {
                match (&mut next.second_tip, second_tip) {
                    (Some(dst), Some(src)) => dst.tip = src.tip,
                    (dst, src) => *dst = src,
                }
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

    pub(super) fn cancel_active_live_slider(&mut self) -> bool {
        let Some(gesture) = self.edit_last_stroke.active_gesture.take() else {
            return false;
        };
        if !gesture.legacy_zero {
            self.edit_last_stroke.retire_gesture(gesture.gesture_id);
        }
        let preset = self.state.brush.preset;
        if gesture.preset == preset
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
        self.engine
            .cancel_live_edit_preview(Some(gesture.gesture_id));
        true
    }

    pub(super) fn handle_live_tool_setting_contact(
        &mut self,
        id: String,
        phase: ContactPhase,
        value: Option<f32>,
        gesture_id: u64,
    ) -> GateResult<UiChange> {
        if gesture_id != 0 && self.edit_last_stroke.is_retired(gesture_id) {
            return Ok(UiChange::default());
        }
        let non_brush = id.starts_with("tonal_")
            || id.starts_with("selection_")
            || id.starts_with("transform_")
            || id.starts_with("figure_")
            || id.starts_with("crop_")
            || (self.layer_interaction.tool.region().is_some() && id != "opacity");
        if !self.edit_last_stroke.enabled || !self.brush_editable() {
            self.cancel_active_live_slider();
            if phase == ContactPhase::Cancel {
                if gesture_id != 0 {
                    self.edit_last_stroke.retire_gesture(gesture_id);
                }
                if gesture_id == 0 || self.edit_last_stroke.phone_slider_gesture == gesture_id {
                    self.state.phone.slider = None;
                    self.edit_last_stroke.phone_slider_gesture = 0;
                }
            }
            if non_brush || !self.brush_editable() {
                return if let Some(value) = value {
                    Ok(self.dispatch(UiAction::SetToolSetting { id, value })?)
                } else {
                    Ok(UiChange::default())
                };
            }
            let record_history = phase == ContactPhase::Up;
            return if let Some(value) = value {
                let (mut regions, wake, _) = self.apply_tool_setting(id, value, record_history)?;
                if self.refresh_commands() {
                    regions |= regions::COMMANDS;
                }
                Ok(self.changed(regions, wake))
            } else if record_history && self.brush_settings.is_some() {
                let preset = self.state.brush.preset;
                self.observe_brush_values(preset);
                self.refresh_brush_settings();
                let mut regions = regions::BRUSH;
                if self.refresh_commands() {
                    regions |= regions::COMMANDS;
                }
                Ok(self.changed(regions, false))
            } else {
                Ok(UiChange::default())
            };
        }
        if non_brush {
            return if let Some(value) = value {
                Ok(self.dispatch(UiAction::SetToolSetting { id, value })?)
            } else {
                Ok(UiChange::default())
            };
        }
        let preset = self.state.brush.preset;
        let stored_id = tool_settings::stored(&id, self.engine.configured_brush()).to_owned();
        let matches_gesture = |g: &LiveSliderGesture| {
            g.preset == preset
                && g.stored_id == stored_id
                && if gesture_id == 0 {
                    g.legacy_zero
                } else {
                    !g.legacy_zero && g.gesture_id == gesture_id
                }
        };
        match phase {
            ContactPhase::Down => {
                if self.edit_last_stroke.is_retired(gesture_id) {
                    return Ok(UiChange::default());
                }
                if !self.tool_setting_offered(&id) && self.bound_brush_setting(&id).is_none() {
                    return Err("This setting is not used by the selected tool".into());
                }
                self.cancel_active_live_slider();
                let before_value = tool_settings::value(self.engine.configured_brush(), &stored_id)
                    .ok_or("This setting is not used by the selected tool")?;
                let legacy_zero = gesture_id == 0;
                let effective_id = if legacy_zero {
                    self.edit_last_stroke.alloc_gesture_id()
                } else {
                    gesture_id
                };
                let before_values = self.tools.values(preset);
                let mut latest_value = before_value;
                if let Some(v) = value {
                    self.apply_transient_brush_setting(&stored_id, v)?;
                    latest_value = v;
                }
                self.edit_last_stroke.outline = None;
                self.edit_last_stroke.active_gesture = Some(LiveSliderGesture {
                    gesture_id: effective_id,
                    legacy_zero,
                    stored_id: stored_id.clone(),
                    preset,
                    before_value,
                    latest_value,
                    before_values,
                });
                if let Some(v) = value
                    && (v - before_value).abs() > f32::EPSILON
                    && self.engine.live_edit_preset_id() == Some(preset)
                {
                    let base_preset = self.state.brush.base;
                    let resolved_curves = mapping_curves_from(self.engine.configured_brush());
                    let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
                        apply_setting_edits(
                            base_preset,
                            accepted,
                            &[(stored_id, v)],
                            None,
                            &resolved_curves,
                        )
                    }));
                    self.engine.preview_last_stroke(effective_id, edit);
                }
                self.refresh_tools();
                Ok(self.changed(regions::BRUSH, true))
            }
            ContactPhase::Move => {
                let Some(value) = value else {
                    return Ok(UiChange::default());
                };
                if self.edit_last_stroke.is_retired(gesture_id) {
                    return Ok(UiChange::default());
                }
                let matches_active = self
                    .edit_last_stroke
                    .active_gesture
                    .as_ref()
                    .is_some_and(matches_gesture);
                if !matches_active {
                    if gesture_id == 0 {
                        return self.handle_live_tool_setting_contact(
                            id,
                            ContactPhase::Down,
                            Some(value),
                            gesture_id,
                        );
                    }
                    return Ok(UiChange::default());
                }
                let (stored_id, effective_id) = {
                    let gesture = self.edit_last_stroke.active_gesture.as_mut().unwrap();
                    gesture.latest_value = value;
                    (gesture.stored_id.clone(), gesture.gesture_id)
                };
                self.apply_transient_brush_setting(&stored_id, value)?;
                if self.engine.live_edit_preset_id() == Some(preset) {
                    let base_preset = self.state.brush.base;
                    let resolved_curves = mapping_curves_from(self.engine.configured_brush());
                    let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
                        apply_setting_edits(
                            base_preset,
                            accepted,
                            &[(stored_id, value)],
                            None,
                            &resolved_curves,
                        )
                    }));
                    self.engine.preview_last_stroke(effective_id, edit);
                }
                self.refresh_tools();
                Ok(self.changed(regions::BRUSH, true))
            }
            ContactPhase::Up => {
                let matches_active = self
                    .edit_last_stroke
                    .active_gesture
                    .as_ref()
                    .is_some_and(matches_gesture);
                let Some(gesture) = matches_active
                    .then(|| self.edit_last_stroke.active_gesture.take())
                    .flatten()
                else {
                    if gesture_id != 0 {
                        return Ok(UiChange::default());
                    }
                    return if let Some(value) = value {
                        Ok(self.dispatch(UiAction::SetToolSetting { id, value })?)
                    } else {
                        Ok(UiChange::default())
                    };
                };
                let final_value = value.unwrap_or(gesture.latest_value);
                let stored_id = gesture.stored_id;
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
                        gesture.before_values,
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
                if (final_value - gesture.before_value).abs() > f32::EPSILON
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
                    self.engine.cancel_live_edit_preview(Some(gesture.gesture_id));
                }
                self.refresh_brush_settings();
                Ok(self.changed(regions::BRUSH | regions::COMMANDS, true))
            }
            ContactPhase::Cancel => {
                let matches_active = self
                    .edit_last_stroke
                    .active_gesture
                    .as_ref()
                    .is_some_and(matches_gesture);
                if gesture_id != 0 {
                    self.edit_last_stroke.retire_gesture(gesture_id);
                }
                if matches_active
                    || (gesture_id != 0 && self.edit_last_stroke.phone_slider_gesture == gesture_id)
                    || (gesture_id == 0 && self.edit_last_stroke.phone_slider_gesture == 0)
                {
                    self.state.phone.slider = None;
                    self.edit_last_stroke.phone_slider_gesture = 0;
                }
                if !matches_active {
                    if gesture_id != 0 {
                        self.engine.cancel_live_edit_preview(Some(gesture_id));
                    }
                    return Ok(UiChange::default());
                }
                self.cancel_active_live_slider();
                self.refresh_brush_settings();
                Ok(self.changed(regions::BRUSH, true))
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
        self.engine.set_brush(brush).map_err(error)?;
        self.engine.set_paint_color(self.state.colors.definition());
        self.engine.set_tool(tool);
        Ok(())
    }

    pub(super) fn last_stroke_outline_deadline(&self) -> Option<u64> {
        self.edit_last_stroke.outline.map(|o| o.deadline_ns)
    }

    pub(super) fn arm_last_stroke_outline(&mut self) {
        if !self.edit_last_stroke.enabled || self.edit_last_stroke.active_gesture.is_some() {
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
                || self.edit_last_stroke.active_gesture.is_some()
                || !valid_target
                || (outline.deadline_ns > 0 && now_ns >= outline.deadline_ns)
            {
                self.edit_last_stroke.outline = None;
                changed |= regions::BRUSH;
            }
        }
        if self.edit_last_stroke.enabled
            && self.edit_last_stroke.active_gesture.is_none()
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
            let bounds = self.state.brush_settings.as_ref().map(|v| v.bounds);
            let next_bar = self.edit_last_stroke_bar(bounds);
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
        if !self.edit_last_stroke.enabled || self.edit_last_stroke.active_gesture.is_some() {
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

    fn last_stroke_document_bounds(&self) -> Option<Rect> {
        let (_, target) = self.engine.live_edit_target()?;
        let visible_bounds = match self.engine.live_edit_status() {
            LiveEditStatus::Ready { visible_bounds }
            | LiveEditStatus::FallbackOnRelease { visible_bounds } => visible_bounds,
            _ => return None,
        };
        if visible_bounds.is_empty() {
            return None;
        }
        let offset = layer_core::offsets::point(self.engine.document().target_offset(target));
        Some(Rect {
            min: Point { x: visible_bounds.min.x + offset.x, y: visible_bounds.min.y + offset.y },
            max: Point { x: visible_bounds.max.x + offset.x, y: visible_bounds.max.y + offset.y },
        })
    }

    fn last_stroke_logical_bounds(&self, doc_bounds: Rect) -> Bounds {
        let transform = self.document_to_logical();
        let corners = [
            transform(Point { x: doc_bounds.min.x, y: doc_bounds.min.y }),
            transform(Point { x: doc_bounds.max.x, y: doc_bounds.min.y }),
            transform(Point { x: doc_bounds.max.x, y: doc_bounds.max.y }),
            transform(Point { x: doc_bounds.min.x, y: doc_bounds.max.y }),
        ];
        let min_x = corners.iter().map(|p| p[0]).fold(f32::INFINITY, f32::min);
        let min_y = corners.iter().map(|p| p[1]).fold(f32::INFINITY, f32::min);
        let max_x = corners.iter().map(|p| p[0]).fold(f32::NEG_INFINITY, f32::max);
        let max_y = corners.iter().map(|p| p[1]).fold(f32::NEG_INFINITY, f32::max);
        Bounds {
            x: min_x,
            y: min_y,
            width: (max_x - min_x).max(0.0),
            height: (max_y - min_y).max(0.0),
        }
    }

    pub(super) fn edit_last_stroke_bar(&self, panel_bounds: Option<Bounds>) -> EditLastStrokeBar {
        let l = &self.state.localization;
        let label = l.text(MessageId::COMMAND_EDIT_LAST_STROKE);
        if !self.edit_last_stroke.enabled {
            return EditLastStrokeBar {
                active: false,
                label,
                status: None,
                show_action: None,
            };
        }
        match self.engine.live_edit_status() {
            LiveEditStatus::NoStroke => {
                let status = if self.configured_brush_live_editable() {
                    l.text(MessageId::BRUSH_EDIT_LAST_STROKE_DRAW_FIRST)
                } else {
                    let brush_name = self.tools.label(self.state.brush.preset, l).unwrap_or_default();
                    let mut args = fluent_bundle::FluentArgs::new();
                    args.set("brush", brush_name.as_ref());
                    Arc::from(l.format(MessageId::BRUSH_EDIT_LAST_STROKE_NOT_AVAILABLE, &args))
                };
                EditLastStrokeBar {
                    active: true,
                    label,
                    status: Some(status),
                    show_action: None,
                }
            }
            LiveEditStatus::TooLong => EditLastStrokeBar {
                active: true,
                label,
                status: Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_TOO_LONG)),
                show_action: None,
            },
            LiveEditStatus::PendingPublication => EditLastStrokeBar {
                active: true,
                label,
                status: None,
                show_action: None,
            },
            LiveEditStatus::FallbackOnRelease { .. } => EditLastStrokeBar {
                active: true,
                label,
                status: Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_UPDATES_ON_RELEASE)),
                show_action: None,
            },
            LiveEditStatus::Ready { visible_bounds } => {
                if visible_bounds.is_empty() {
                    return EditLastStrokeBar {
                        active: true,
                        label,
                        status: None,
                        show_action: None,
                    };
                }
                let Some(doc_bounds) = self.last_stroke_document_bounds() else {
                    return EditLastStrokeBar {
                        active: true,
                        label,
                        status: None,
                        show_action: None,
                    };
                };
                let (work_area, _) = self.logical_work_area();
                let stroke_rect = self.last_stroke_logical_bounds(doc_bounds);
                let visible_in_work = rect_intersection(stroke_rect, work_area);
                let visible_area = visible_in_work.width * visible_in_work.height;
                if visible_area <= 1.0 {
                    return EditLastStrokeBar {
                        active: true,
                        label,
                        status: Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_OFF_SCREEN)),
                        show_action: Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_SHOW)),
                    };
                }
                if let Some(panel) = panel_bounds {
                    let covered = rect_intersection(visible_in_work, panel);
                    let covered_area = covered.width * covered.height;
                    if covered_area >= visible_area * 0.95 {
                        return EditLastStrokeBar {
                            active: true,
                            label,
                            status: Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_BEHIND_PANEL)),
                            show_action: Some(l.text(MessageId::BRUSH_EDIT_LAST_STROKE_SHOW)),
                        };
                    }
                }
                EditLastStrokeBar {
                    active: true,
                    label,
                    status: None,
                    show_action: None,
                }
            }
        }
    }

    fn logical_work_area(&self) -> (Bounds, f32) {
        let dpi = self.logical_viewport.map_or(1.0, |v| {
            (self.state.camera.viewport[0] as f32 / v[0].max(1.0)).max(f32::EPSILON)
        });
        let [x, y, width, height] = self.state.camera.work_area;
        (
            Bounds {
                x: x / dpi,
                y: y / dpi,
                width: width / dpi,
                height: height / dpi,
            },
            dpi,
        )
    }

    pub(super) fn show_last_stroke(&mut self) -> Result<UiChange, String> {
        self.require_navigation_idle()?;
        let Some(doc_bounds) = self.last_stroke_document_bounds() else {
            return Ok(UiChange::default());
        };
        let (work_area, dpi) = self.logical_work_area();
        let target_logical = if let Some(panel) = self.state.brush_settings.as_ref().map(|v| v.bounds) {
            free_rects_outside(work_area, panel)
                .into_iter()
                .filter(|r| r.width >= 48.0 && r.height >= 48.0)
                .max_by(|a, b| (a.width * a.height).total_cmp(&(b.width * b.height)))
                .unwrap_or(work_area)
        } else {
            work_area
        };
        let phys_left = target_logical.x * dpi;
        let phys_top = target_logical.y * dpi;
        let phys_w = (target_logical.width * dpi).max(1.0);
        let phys_h = (target_logical.height * dpi).max(1.0);
        let margin = (16.0 * dpi).min(phys_w * 0.25).min(phys_h * 0.25);
        let (sin, cos) = self.state.camera.rotation.sin_cos();
        let bw = (doc_bounds.max.x - doc_bounds.min.x).max(1.0);
        let bh = (doc_bounds.max.y - doc_bounds.min.y).max(1.0);
        let rw = (cos.abs() * bw + sin.abs() * bh).max(1.0);
        let rh = (sin.abs() * bw + cos.abs() * bh).max(1.0);
        let fit_zoom = (((phys_w - 2.0 * margin).max(1.0) / rw)
            .min((phys_h - 2.0 * margin).max(1.0) / rh))
            .clamp(MIN_ZOOM, MAX_ZOOM);
        self.remember_view();
        if self.state.camera.zoom > fit_zoom {
            self.state.camera.zoom = fit_zoom;
        }
        let doc_center = [
            (doc_bounds.min.x + doc_bounds.max.x) * 0.5,
            (doc_bounds.min.y + doc_bounds.max.y) * 0.5,
        ];
        self.state.camera.place(
            doc_center,
            [phys_left + phys_w * 0.5, phys_top + phys_h * 0.5],
        );
        self.initial_fit = false;
        self.sync_camera();
        self.arm_last_stroke_outline();
        self.refresh_brush_settings();
        Ok(self.changed(regions::CAMERA | regions::BRUSH, true))
    }
}
