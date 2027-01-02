use std::sync::Arc;

use layer_core::{BrushSnapshot, Point, Rect, SourceTarget};
use layer_engine::{LiveBrushEdit, LiveContactMetadata, LiveEditNotice, LiveEditStatus};

use super::*;
use crate::brush_settings::{BrushSettingsAction, EditLastStrokeBar, TipTarget};

const LAST_STROKE_OUTLINE_DURATION_NS: u64 = 450_000_000;
const SESSION_GESTURE_PREFIX: u64 = 0x01 << 56;
const ZERO_SETTING_STREAM: u64 = u64::MAX - 256;

fn tip_override_mask<'a>(edits: impl IntoIterator<Item = &'a str>) -> u16 {
    edits.into_iter().fold(0u16, |m, id| match tool_settings::own_setting(id) { Some(o) => m | (u16::from(deferred_edits::tip_setting_bit(o)) << 8), None => m | u16::from(deferred_edits::tip_setting_bit(id)) })
}

type RulePlace = (TipTarget, layer_core::BrushTarget, layer_core::BrushSensor, usize);
type ResolvedMappingCurve = (RulePlace, layer_core::BrushCurve);

pub(crate) struct BrushSettingPreview {
    pub preset: u32, pub erasing: bool, pub figure_outline: bool, pub participated: bool,
    pub range: Option<NumericControl>, pub link_origin: Option<(&'static str, [f32; 2])>,
    pub writes: tool_settings::SettingEdits, pub tip_link: Option<TipLink>,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum SettingStart {
    Drying(WatercolorDrying), GuideOpacity(f32), GuideThickness(f32), GuideLines(u8),
    TonalSoftness(f32), TonalCustom(usize, f32),
    SelBrushSize(f32), SelBrushHardness(f32), SelBrushOpacity(f32),
    SelRatio(usize, f32), SelSize(usize, f32), SelFeather(f32), SelSnap { polygon: bool, distance: f32 },
    RegionValue(&'static str, f32), RegionEdges(layer_render::RegionEdges),
}

impl SettingStart {
    pub(crate) fn value(self) -> f32 {
        match self {
            Self::Drying(v) => v.seconds(),
            Self::GuideLines(v) => f32::from(v),
            Self::RegionEdges(layer_render::RegionEdges::GrowShrink(v)) => v as f32,
            Self::RegionEdges(_) => 0.,
            Self::GuideOpacity(v) | Self::GuideThickness(v) | Self::TonalSoftness(v) | Self::TonalCustom(_, v)
            | Self::SelBrushSize(v) | Self::SelBrushHardness(v) | Self::SelBrushOpacity(v) | Self::SelRatio(_, v)
            | Self::SelSize(_, v) | Self::SelFeather(v) | Self::SelSnap { distance: v, .. } | Self::RegionValue(_, v) => v,
        }
    }
}

pub(crate) enum SettingEditKind {
    LiveBrush {
        preset: u32, erasing: bool, before_value: f32, requested_value: Option<f32>,
        before_values: Box<crate::brush_settings::BrushValues>, target_generation: Option<u64>, engine_gesture_id: u64,
    },
    Brush(Box<BrushSettingPreview>),
    Setting { before_value: f32, start: Option<SettingStart> },
    VectorWidth { engine_gesture_id: u64 },
    Liquify,
}

pub(crate) fn changes_preset(before_value: f32, requested: Option<f32>) -> bool {
    requested.is_some_and(|value| (value - before_value).abs() > f32::EPSILON)
}

#[derive(Clone, Debug)]
pub(crate) struct ActiveRing {
    pub bubble: u32,
    pub arc: RingArc,
    pub numeric: NumericControl,
    pub at: [f32; 2],
}

pub(crate) struct ActiveSettingEdit {
    pub id: ContactId,
    pub legacy_zero: bool,
    pub ring: Option<ActiveRing>,
    pub surface: ControlSurface,
    pub setting_id: String,
    pub places: crate::control_offers::EditPlaces,
    pub tap: crate::control_offers::BarTap,
    pub phone_rail: Option<(ToolbarControl, f32, crate::ToolbarContext)>,
    pub kind: SettingEditKind,
    pub open_text_before: Option<(OccurrenceHandle, layer_core::authored::vector::VectorObject)>,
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

fn rule_place(tip: TipTarget, rules: &[layer_core::BrushMapping], index: usize) -> RulePlace {
    let (target, sensor) = (rules[index].target, rules[index].sensor);
    (tip, target, sensor, rules[..index].iter().filter(|rule| (rule.target, rule.sensor) == (target, sensor)).count())
}

fn mapping_curves_from(brush: &BrushSnapshot) -> Vec<ResolvedMappingCurve> {
    [TipTarget::Primary, TipTarget::Second].into_iter().map(|tip| (tip, tool_settings::rules(brush, tip)))
        .flat_map(|(tip, rules)| rules.iter().enumerate().map(move |(index, rule)| (rule_place(tip, rules, index), rule.curve))).collect()
}

fn curve_at(curves: &[ResolvedMappingCurve], place: RulePlace) -> Option<layer_core::BrushCurve> {
    curves.iter().find(|(at, _)| *at == place).map(|(_, curve)| *curve)
}

struct TipSnapshotDelta {
    target: TipTarget,
    tip: layer_core::BrushTip,
    tip_images: Arc<[layer_core::BrushTipImage]>,
    tip_colors: Arc<[Option<layer_core::PictureColor>]>,
    tip_ids: Arc<[Arc<str>]>,
}

impl TipSnapshotDelta {
    fn capture(configured: &BrushSnapshot, target: TipTarget) -> Option<Self> {
        match target {
            TipTarget::Primary => Some(Self {
                target,
                tip: configured.tip.clone(),
                tip_images: configured.tip_images.clone(),
                tip_colors: configured.tip_colors.clone(),
                tip_ids: configured.tip_ids.clone(),
            }),
            TipTarget::Second => Some(Self {
                target,
                tip: tool_settings::second_tip_image(configured)?.clone(),
                tip_images: configured
                    .second_brush
                    .as_ref()
                    .map(|second| second.brush.tip_images.clone())
                    .unwrap_or_default(),
                tip_colors: Default::default(),
                tip_ids: Default::default(),
            }),
        }
    }

    fn apply(&self, brush: &mut BrushSnapshot) {
        match self.target {
            TipTarget::Primary => {
                brush.tip = self.tip.clone();
                brush.tip_images = self.tip_images.clone();
                brush.tip_colors = self.tip_colors.clone();
                brush.tip_ids = self.tip_ids.clone();
            }
            TipTarget::Second => {
                tool_settings::set_second_tip_image(brush, self.tip.clone());
                if let Some(second) = brush.second_brush.as_mut() {
                    second.brush.tip_images = self.tip_images.clone();
                }
            }
        }
    }
}

struct LiveBrushDelta {
    base_preset: u32,
    edits: Vec<(String, f32)>,
    second_mode: Option<u8>,
    second_tip_fallback: Option<layer_core::BrushTip>,
    tips: [Option<TipSnapshotDelta>; 2],
    textures: [Option<(TipTarget, Option<layer_core::BrushGrain>)>; 2],
    secondary_color: [f32; 4],
    secondary_color_edited: bool,
    synced_second_main_flow: Option<f32>,
    curve_keys: Vec<crate::BrushCurveKey>,
    own_overrides: std::collections::BTreeSet<crate::BrushCurveKey>,
    resolved_curves: Vec<ResolvedMappingCurve>,
}

#[derive(Default)]
struct LiveBrushDeltaSpec {
    edits: Vec<(String, f32)>,
    second_tip_fallback: Option<layer_core::BrushTip>,
    tips: [bool; 2],
    textures: [bool; 2],
    secondary_color: bool,
    curve_keys: Vec<crate::BrushCurveKey>,
}

impl LiveBrushDelta {
    fn apply(self, accepted: &BrushSnapshot) -> Option<BrushSnapshot> {
        let had_second_color = accepted.uses_second_color();
        let mut next = accepted.clone();
        if let Some(mode) = self.second_mode {
            tool_settings::set_second_mode(&mut next, mode);
        }
        for tip in self.tips.into_iter().flatten() {
            tip.apply(&mut next);
        }
        for (target, grain) in self.textures.into_iter().flatten() {
            apply_grain_texture(&mut next, target, grain);
        }
        if !self.edits.is_empty() {
            next = apply_setting_edits(
                self.base_preset,
                &next,
                &self.edits,
                self.second_tip_fallback.as_ref(),
                &self.resolved_curves,
            )?;
        }
        if self.secondary_color_edited
            || !had_second_color
                && next.uses_second_color()
                && next.color_dynamics.secondary_color_source == layer_core::SecondColorSource::ColorPanel
        {
            next.color_dynamics.secondary_color_rgba_linear = self.secondary_color;
        }
        if let Some(second) = next.second_brush.as_mut() {
            second.main_flow = self.synced_second_main_flow;
        }
        apply_matching_curves(&mut next, &self.curve_keys, &self.own_overrides, &self.resolved_curves);
        Some(next)
    }
}

fn apply_grain_texture(brush: &mut BrushSnapshot, target: TipTarget, src: Option<layer_core::BrushGrain>) {
    let Some(part) = tool_settings::part_mut(brush, target) else { return };
    let stamp = part.is_stamp();
    match (&mut part.grain, src) {
        (Some(dst), Some(src)) => {
            dst.texture = src.texture;
            dst.color = src.color;
        }
        (dst @ None, Some(src)) => *dst = Some(src),
        (Some(_), None) if stamp => part.grain = None,
        (Some(dst), None) => {
            dst.texture = None;
            dst.color = None;
        }
        (None, None) => {}
    }
}

fn apply_matching_curves(
    brush: &mut BrushSnapshot,
    keys: &[crate::BrushCurveKey],
    own_overrides: &std::collections::BTreeSet<crate::BrushCurveKey>,
    resolved_curves: &[ResolvedMappingCurve],
) {
    tool_settings::recurve(brush, |tip, rules, index| keys.iter().any(|key| key.drives(tip, rules, index, |own| own_overrides.contains(&own)))
        .then(|| curve_at(resolved_curves, rule_place(tip, rules, index))).flatten());
}

fn apply_setting_edits(
    base_preset: u32,
    accepted: &BrushSnapshot,
    edits: &[(String, f32)],
    second_tip_fallback: Option<&layer_core::BrushTip>,
    resolved_curves: &[ResolvedMappingCurve],
) -> Option<BrushSnapshot> {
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
    let existed = |tip, rule: &layer_core::BrushMapping| tool_settings::rules(accepted, tip).iter().any(|old| (old.target, old.sensor) == (rule.target, rule.sensor));
    tool_settings::recurve(&mut settled, |tip, rules, index| (!existed(tip, &rules[index]))
        .then(|| curve_at(resolved_curves, rule_place(tip, rules, index))).flatten());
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
        self.disable_edit_last_stroke(control_offers::RetireEnd::Finish)
    }

    pub(super) fn has_active_live_slider(&self) -> bool {
        self.controls.active_settings.iter().any(|e| matches!(e.kind, control_offers::SettingEditKind::LiveBrush { .. }))
    }

    pub(super) fn disable_edit_last_stroke(&mut self, end: control_offers::RetireEnd) -> u32 {
        if !self.edit_last_stroke.enabled
            && !self.has_active_live_slider()
            && self.edit_last_stroke.active_curve_gesture.is_none()
        {
            return 0;
        }
        let retired = self.retire_controls(end, Self::holds_live_brush).map_or(0, |c| c.regions);
        self.edit_last_stroke.enabled = false;
        self.edit_last_stroke.outline = None;
        self.engine.cancel_live_edit_preview(None);
        self.refresh_tools_inner(false);
        self.refresh_brush_settings();
        self.refresh_commands();
        retired | regions::BRUSH | regions::COMMANDS
    }

    pub(super) fn toggle_edit_last_stroke(&mut self) -> GateResult<(u32, bool)> {
        if !self.state.command_available(CommandId::EditLastStroke) {
            return Err("Update last stroke is unavailable on this platform".into());
        }
        if self.edit_last_stroke.enabled {
            let regions = self.disable_edit_last_stroke(control_offers::RetireEnd::Cancel);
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
        self.refresh_tools_inner(false);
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
        self.edit_last_stroke.outline = None;
        self.invalidate_live_edit_for_brush_change();
    }

    fn settle_live_brush_delta(&mut self, spec: LiveBrushDeltaSpec) {
        if !self.edit_last_stroke.enabled {
            self.invalidate_live_edit_for_brush_change();
            return;
        }
        let preset = self.state.brush.preset;
        if self.engine.live_edit_preset_id() != Some(preset) {
            return;
        }
        let configured = self.engine.configured_brush();
        let second_mode = spec.edits.iter().find(|(id, _)| id == "second_mode").map(|&(_, mode)| mode as u8);
        let second_tip_fallback = spec.second_tip_fallback.or_else(|| {
            second_mode.and_then(|_| tool_settings::second_tip_image(configured).cloned())
        });
        let tips = [TipTarget::Primary, TipTarget::Second].map(|target| {
            spec.tips[target as usize].then(|| TipSnapshotDelta::capture(configured, target)).flatten()
        });
        let textures = [TipTarget::Primary, TipTarget::Second].map(|target| {
            spec.textures[target as usize]
                .then(|| (target, tool_settings::part(configured, target).and_then(|part| part.grain.clone())))
        });
        let secondary_color_edited = spec.secondary_color
            || spec.edits.iter().any(|(id, _)| id == tool_settings::SECOND_COLOR_SOURCE);
        let own_overrides = if spec.curve_keys.iter().any(|k| !k.is_setting()) {
            self.tools.own_curve_keys(preset, &configured.mappings)
        } else {
            std::collections::BTreeSet::new()
        };
        let size_and_flow = ["size", "flow"].map(|id| {
            spec.edits.iter().rev().find(|(edited, _)| edited == id).map(|&(_, value)| value)
        });
        let tip_overrides = tip_override_mask(spec.edits.iter().map(|(id, _)| id.as_str()));
        let delta = LiveBrushDelta {
            base_preset: self.state.brush.base,
            edits: spec.edits,
            second_mode,
            second_tip_fallback,
            tips,
            textures,
            secondary_color: configured.color_dynamics.secondary_color_rgba_linear,
            secondary_color_edited,
            synced_second_main_flow: configured.second_brush.as_ref().and_then(|s| s.main_flow),
            curve_keys: spec.curve_keys,
            own_overrides,
            resolved_curves: mapping_curves_from(configured),
        };
        let apply = Box::new(move |accepted: &BrushSnapshot| delta.apply(accepted));
        let edit = if size_and_flow.iter().any(Option::is_some) || tip_overrides != 0 {
            LiveBrushEdit::Request { size_and_flow, tip_overrides, apply }
        } else {
            LiveBrushEdit::Apply(apply)
        };
        self.engine.settle_last_stroke(edit);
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
        self.settle_live_brush_delta(LiveBrushDeltaSpec {
            edits,
            second_tip_fallback,
            curve_keys: reset_curve_keys,
            ..Default::default()
        });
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
            crate::BrushCurveKey::Setting(_) | crate::BrushCurveKey::Channel(..) => std::collections::BTreeSet::new(),
        };
        let edit = LiveBrushEdit::Apply(Box::new(move |accepted| {
            let mut next = accepted.clone();
            let compiled = crate::tools::preview_curve_edit(&mut next, key, &points);
            tool_settings::recurve(&mut next, |tip, rules, index| key.drives(tip, rules, index, |own| own_overrides.contains(&own)).then_some(compiled));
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
        self.on_live_brush_tip_with_edits(target, Vec::new());
    }

    pub(super) fn on_live_brush_tip_with_edits(&mut self, target: TipTarget, edits: Vec<(String, f32)>) {
        let mut tips = [false; 2];
        tips[target as usize] = true;
        self.settle_live_brush_delta(LiveBrushDeltaSpec { edits, tips, ..Default::default() });
    }

    pub(super) fn on_live_brush_texture_edited(&mut self, target: TipTarget) {
        self.on_live_brush_texture_with_edits(target, Vec::new());
    }

    pub(super) fn on_live_brush_texture_with_edits(&mut self, target: TipTarget, edits: Vec<(String, f32)>) {
        let mut textures = [false; 2];
        textures[target as usize] = true;
        self.settle_live_brush_delta(LiveBrushDeltaSpec { edits, textures, ..Default::default() });
    }

    pub(super) fn on_live_brush_secondary_color_edited(&mut self) {
        self.settle_live_brush_delta(LiveBrushDeltaSpec { secondary_color: true, ..Default::default() });
    }

    pub(super) fn on_live_brush_replaced(&mut self) {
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
        let edits = delta.overrides.settings.keys()
            .chain(self.is_erasing().then(|| delta.eraser_values.keys()).into_iter().flatten())
            .filter_map(|key| {
                let stored = tool_settings::stored(key, configured).to_owned();
                tool_settings::value(configured, &stored).map(|value| (stored, value))
            })
            .collect();
        self.settle_live_brush_delta(LiveBrushDeltaSpec {
            edits,
            tips: [delta.overrides.tip.is_some(), delta.overrides.second_tip.is_some()],
            textures: [delta.overrides.texture.is_some(), delta.overrides.second_texture.is_some()],
            secondary_color: !delta.overrides.colors.is_empty(),
            curve_keys: delta.overrides.curves.keys().copied().collect(),
            ..Default::default()
        });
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

    pub(crate) fn live_edit_requested_value(&self, id: &str) -> Option<f32> {
        let ok = matches!(id, "size" | "flow")
            && self.edit_last_stroke.enabled
            && self.engine.live_edit_preset_id() == Some(self.state.brush.preset);
        let [size, flow] = ok.then(|| self.engine.live_edit_requested_size_and_flow()).flatten()?;
        Some(if id == "size" { size } else { flow })
    }

    pub(crate) fn live_edit_varies_tip(&self, id: &str) -> bool {
        let bit = tip_override_mask([id]);
        bit != 0
            && self.edit_last_stroke.enabled
            && self.engine.live_edit_preset_id() == Some(self.state.brush.preset)
            && (bit & self.engine.live_edit_varying_tip_mask() != 0)
    }

    fn live_brush_redraws(&self, setting_id: &str, before_value: f32, edits: &[(String, f32)], target_generation: Option<u64>) -> bool {
        if target_generation.is_none() || self.engine.live_edit_target_generation() != target_generation { return false; }
        let Some(accepted) = self.engine.live_edit_accepted_brush() else { return true; };
        edits.iter().any(|(id, v)| (*v - tool_settings::value(accepted, id).unwrap_or(if id == setting_id { before_value } else { *v })).abs() > f32::EPSILON)
            || self.engine.live_edit_settle_pending()
            || (tip_override_mask(edits.iter().map(|(id, _)| id.as_str())) & self.engine.live_edit_varying_tip_mask() != 0)
    }

    fn live_brush_edit_for(&self, preset: u32, edits: tool_settings::SettingEdits) -> Option<LiveBrushEdit> {
        (self.engine.live_edit_preset_id() == Some(preset)).then(|| {
            let base_preset = self.state.brush.base;
            let resolved_curves = mapping_curves_from(self.engine.configured_brush());
            let size_and_flow = ["size", "flow"].map(|id| edits.iter().find(|(edited, _)| edited == id).map(|&(_, value)| value));
            let tip_overrides = tip_override_mask(edits.iter().map(|(id, _)| id.as_str()));
            LiveBrushEdit::Request { size_and_flow, tip_overrides, apply: Box::new(move |accepted| apply_setting_edits(base_preset, accepted, &edits, None, &resolved_curves)) }
        })
    }

    fn restore_live_brush_config(&mut self, preset: u32, erasing: bool) -> Result<(), String> {
        let mut brush = self.tools.brush_in_for(preset, self.engine.document().composition().color.space, erasing)?;
        self.prepare_brush_tips(&mut brush, true)?;
        self.state.brush.diameter = brush.diameter;
        self.state.brush.opacity = brush.opacity;
        self.engine.set_brush(brush).map_err(error)?;
        self.apply_brush_inner(false)
    }

    pub(crate) fn move_live_brush_edit(&mut self, preset: u32, setting_id: &str, before_value: f32, value: f32, target_generation: Option<u64>, effective_id: u64) -> Result<(), String> {
        let edits = self.setting_edits(setting_id, value);
        self.apply_transient_brush_settings(&edits)?;
        if self.live_brush_redraws(setting_id, before_value, &edits, target_generation) {
            if let Some(edit) = self.live_brush_edit_for(preset, edits) { self.engine.preview_last_stroke(effective_id, edit); }
        } else {
            self.engine.cancel_live_edit_preview(Some(effective_id));
        }
        self.refresh_tools_inner(false);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_live_brush_edit(
        &mut self, preset: u32, erasing: bool, setting_id: &str, before_value: f32, target_generation: Option<u64>,
        requested: Option<f32>, before_values: crate::brush_settings::BrushValues, effective_id: u64,
    ) -> GateResult<UiChange> {
        let needs_preset_write = changes_preset(before_value, requested);
        let needs_drawing_settle = requested.is_some_and(|v| self.live_brush_redraws(setting_id, before_value, &self.plan_setting_edits(self.engine.configured_brush(), preset, setting_id, v, self.controls.acting != Some(crate::ControlSurface::BrushSettings), None).0, target_generation));
        if !needs_preset_write && !needs_drawing_settle {
            self.engine.cancel_live_edit_preview(Some(effective_id));
            if self.state.brush.preset == preset && self.is_erasing() == erasing {
                let _ = self.restore_live_brush_config(preset, erasing);
            }
            self.refresh_brush_settings();
            return Ok(self.changed(regions::BRUSH, false));
        }
        let final_value = requested.unwrap();
        let edits = if needs_preset_write {
            self.check_session_gate()?;
            let edits = self.setting_edits(setting_id, final_value);
            for (id, value) in &edits { tool_settings::edit(self.engine.configured_brush(), id, *value, &self.state.localization)?; }
            self.try_mutate_session(|m| edits.iter().try_for_each(|(id, value)| m.tools.set_override_for(preset, id, *value, erasing, m.localization)))?;
            self.restore_live_brush_config(preset, erasing)?;
            edits
        } else {
            if self.state.brush.preset == preset && self.is_erasing() == erasing { self.restore_live_brush_config(preset, erasing)?; }
            self.setting_edits(setting_id, final_value)
        };
        if needs_preset_write && self.brush_settings.is_some() {
            let after_values = self.tools.values(preset);
            let brush_title = self
                .tools
                .label(preset, &self.state.localization)
                .unwrap_or_default();
            let setting_label = tool_settings::label_for(setting_id, &self.state.localization)
                .unwrap_or_else(|| Arc::from(setting_id));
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
        if needs_drawing_settle {
            if let Some(edit) = self.live_brush_edit_for(preset, edits) { self.engine.settle_last_stroke(edit); }
        } else {
            self.engine.cancel_live_edit_preview(Some(effective_id));
        }
        self.refresh_tools_inner(false);
        self.refresh_brush_settings();
        Ok(self.changed(regions::BRUSH | regions::COMMANDS, true))
    }

    pub(crate) fn cancel_live_brush_edit(&mut self, preset: u32, erasing: bool, effective_id: u64) {
        if self.state.brush.preset == preset && self.is_erasing() == erasing { let _ = self.restore_live_brush_config(preset, erasing); }
        self.engine.cancel_live_edit_preview(Some(effective_id));
    }

    pub(super) fn is_preference_setting(&self, id: &str) -> bool { self.preference_setting(id).is_some() }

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

    fn capture_setting_start(&self, route: crate::session::SettingRoute, id: &str) -> Option<SettingStart> {
        use crate::session::SettingRoute as R;
        use SettingStart as S;
        let (sel, reg) = (&self.selection_tools.options, &self.region_tools);
        Some(match (route, id) {
            (R::DryingTime, _) => S::Drying(self.state.settings.watercolor_drying),
            (R::GuideLook, rulers::GUIDE_OPACITY) => S::GuideOpacity(self.state.settings.guide_look.opacity),
            (R::GuideLook, rulers::GUIDE_THICKNESS) => S::GuideThickness(self.state.settings.guide_look.thickness),
            (R::GuideLook, rulers::GUIDE_LINES) => S::GuideLines(self.state.settings.guide_look.lines),
            (R::Tonal, "tonal_softness") => S::TonalSoftness(sel.tonal.softness),
            (R::Tonal, "tonal_lower") => S::TonalCustom(0, sel.tonal.custom[0]),
            (R::Tonal, "tonal_upper") => S::TonalCustom(1, sel.tonal.custom[1]),
            (R::SelectionBrush, "selection_brush_size") => S::SelBrushSize(sel.brush.size),
            (R::SelectionBrush, "selection_brush_hardness") => S::SelBrushHardness(sel.brush.hardness),
            (R::SelectionBrush, "selection_brush_opacity") => S::SelBrushOpacity(sel.brush.opacity),
            (R::Selection, "selection_ratio_width") => S::SelRatio(0, sel.ratio[0]),
            (R::Selection, "selection_ratio_height") => S::SelRatio(1, sel.ratio[1]),
            (R::Selection, "selection_feather") => S::SelFeather(sel.feather),
            (R::Selection, "selection_width") => S::SelSize(0, sel.size[0]),
            (R::Selection, "selection_height") => S::SelSize(1, sel.size[1]),
            (R::Selection, "selection_snap_distance") => {
                let polygon = sel.tool == SelectionTool::Polygon;
                S::SelSnap { polygon, distance: if polygon { sel.polygon.distance } else { sel.lasso.distance } }
            }
            (R::Region, "tolerance") => S::RegionValue("tolerance", self.settled_fill_options().0),
            (R::Region, "grain_depth") => S::RegionValue("grain_depth", reg.texture_strength),
            (R::Region | R::RefineEdge, refine_edge::EDGE_SIZE) => S::RegionValue(refine_edge::EDGE_SIZE, reg.edge_size),
            (R::Region, "unfilled_size") => S::RegionValue("unfilled_size", reg.unfilled_size),
            (R::Region, "edge_offset") => S::RegionEdges(reg.refinement.edges),
            _ => return None,
        })
    }

    fn preference_changed_from(&self, start: Option<SettingStart>) -> bool {
        match start {
            Some(SettingStart::Drying(v)) => self.state.settings.watercolor_drying != v,
            Some(SettingStart::GuideOpacity(v)) => self.state.settings.guide_look.opacity != v,
            Some(SettingStart::GuideThickness(v)) => self.state.settings.guide_look.thickness != v,
            Some(SettingStart::GuideLines(v)) => self.state.settings.guide_look.lines != v,
            _ => false,
        }
    }

    pub(crate) fn shown_setting_value(&self, id: &str) -> Option<f32> {
        self.state.tool_settings.iter().find(|s| s.id == id).map(|s| s.value).or_else(|| self.bound_setting(id).map(|s| s.value))
    }

    pub(crate) fn prepared_tools_excluding(&self, preset: u32, exclude: Option<ContactId>) -> tools::ToolMemory {
        let mut mem = self.tools.copy_preset(preset);
        for edit in &self.controls.active_settings {
            if Some(edit.id) != exclude && let SettingEditKind::Brush(b) = &edit.kind && b.preset == preset {
                for (id, value) in &b.writes { let _ = mem.set_override_for(preset, id, *value, b.erasing, &self.state.localization); }
            }
        }
        mem
    }
    pub(crate) fn prepared_tools_for(&self, preset: u32) -> tools::ToolMemory { self.prepared_tools_excluding(preset, None) }
    pub(crate) fn prepared_brush_with(
        &self, preset: u32, space: layer_core::color::RgbSpace, erasing: bool,
        overlay: Option<(u32, bool, &'static str, f32)>,
    ) -> Result<BrushSnapshot, String> {
        let mut mem = self.prepared_tools_for(preset);
        if let Some((op, oe, id, value)) = overlay && op == preset && oe == erasing {
            let _ = mem.set_override_for(preset, id, value, erasing, &self.state.localization);
        }
        mem.brush_in_for(preset, space, erasing)
    }
    pub(crate) fn prepared_brush_in_for(&self, preset: u32, space: layer_core::color::RgbSpace, erasing: bool) -> Result<BrushSnapshot, String> {
        self.prepared_brush_with(preset, space, erasing, None)
    }
    pub(crate) fn brush_tip_link_origin(&self, brush: &BrushSnapshot, preset: u32, id: &str, surface: Option<ControlSurface>) -> Option<(&'static str, [f32; 2])> {
        if surface == Some(ControlSurface::BrushSettings) { return None; }
        let own = if tool_settings::choice(id).is_some() { id }
            else if id == tool_settings::THINNEST_LINE { tool_settings::SIZE_BY_PRESSURE }
            else { tool_settings::stored(id, brush) };
        let other = tool_settings::other_tip(own, brush)?;
        let now = tool_settings::value(brush, own).zip(tool_settings::value(brush, other)).map(|(a, b)| [a, b])?;
        Some((other, self.tip_link.as_ref().filter(|l| (l.preset, l.other, l.wrote) == (preset, other, now)).map_or(now, |l| l.from)))
    }
    pub(crate) fn brush_setting_amends_last_stroke(&self, id: &str) -> bool {
        let (preset, erasing) = (self.state.brush.preset, self.is_erasing());
        let live = self.live_brush_setting_place(id, preset, erasing).is_some();
        !(self.mask_paint_dry() && live)
            && self.working_write(Some(id), preset, erasing) == deferred_edits::WorkingWrite::Ordinary
            && self.edit_last_stroke.enabled
            && ((!tool_settings::is_working_setting(id) && !live) || self.engine.live_edit_preset_id() == Some(preset))
    }
    pub(crate) fn has_brush_preview_for(&self, preset: u32, erasing: bool) -> bool {
        self.controls.active_settings.iter().any(|e| matches!(&e.kind, SettingEditKind::Brush(b) if b.preset == preset && b.erasing == erasing))
    }

    #[allow(clippy::too_many_arguments)]
    fn plan_brush_preview(
        &mut self, exclude: Option<ContactId>, preset: u32, erasing: bool, figure_outline: bool,
        setting_id: &str, surface: ControlSurface, link_origin: Option<(&'static str, [f32; 2])>, value: f32,
    ) -> Result<(tool_settings::SettingEdits, Option<TipLink>), String> {
        if figure_outline { NumericControl::outline_width().validate(value, MessageId::RESOURCES_PATH_WIDTH).map_err(|r| r.message(&self.state.localization))?; }
        let space = self.engine.document().composition().color.space;
        let mut mem = self.prepared_tools_excluding(preset, exclude);
        let mut brush = mem.brush_in_for(preset, space, erasing)?;
        let (mut writes, tip_link) = if figure_outline { (vec![("size".to_owned(), value)], None) }
            else { self.plan_setting_edits(&brush, preset, setting_id, value, surface != ControlSurface::BrushSettings, link_origin) };
        for (id, v) in &mut writes {
            *id = tool_settings::stored(id, &brush).to_owned();
            tool_settings::edit(&brush, id, *v, &self.state.localization)?;
            mem.set_override_for(preset, id, *v, erasing, &self.state.localization)?;
            brush = mem.brush_in_for(preset, space, erasing)?;
        }
        self.prepare_brush_tips(&mut brush, true)?;
        brush.diameter = brush.resolved_diameter();
        if preset == self.state.brush.preset && erasing == self.is_erasing() { let _ = stroke_paint(self.state.brush.tool, &self.state.colors, space, &mut brush)?; }
        brush.validate().map_err(error)?;
        Ok((writes, tip_link))
    }

    fn note_brush_move_ui(&mut self, setting_id: &str, value: f32) {
        if let Some(s) = self.brush_settings.as_mut() {
            if let Some(entry) = tool_settings::dynamic(setting_id).filter(|_| value == 0.0) { s.held_responses.insert(entry.id); }
            s.undo_focus = true;
        }
    }

    fn sync_brush_preview_display(&mut self, preset: u32, erasing: bool, tip_mask: u8) -> Result<(), String> {
        if preset == self.state.brush.preset && erasing == self.is_erasing() { self.reconfigure_active_brush_with_tip(false, tip_mask) } else { self.refresh_tools_inner(false); Ok(()) }
    }

    pub(crate) fn revalidate_brush_previews(&mut self) -> bool {
        let space = self.engine.document().composition().color.space;
        let drop_ids: Vec<ContactId> = self.controls.active_settings.iter().filter_map(|edit| {
            let SettingEditKind::Brush(b) = &edit.kind else { return None };
            let ok = self.tools.exists(b.preset) && (!b.erasing || self.tools.can_erase(b.preset))
                && self.tools.brush_in_for(b.preset, space, b.erasing).is_ok_and(|base| {
                    let field_ok = if b.figure_outline { self.tools.tool_of(b.preset).is_some_and(|t| t != Tool::Eraser) && base.draws_vector_lines() } else {
                        (tool_settings::supports(&base, &edit.setting_id)
                            || tool_settings::choice(&edit.setting_id).is_some_and(|c| c.applies(&base))
                            || (edit.setting_id == tool_settings::COLOR_MIXING && tool_settings::mixes_color(&base)))
                            && match (&b.range, tool_settings::numeric_for(&base, &edit.setting_id)) { (Some(o), Some(c)) => o.same_rules(&c), (None, None) => true, _ => false }
                    };
                    field_ok && (b.writes.is_empty() || {
                        let mut mem = self.tools.copy_preset(b.preset);
                        b.writes.iter().all(|(k, v)| mem.set_override_for(b.preset, k, *v, b.erasing, &self.state.localization).is_ok())
                            && mem.brush_in_for(b.preset, space, b.erasing).is_ok_and(|mut n| { n.diameter = n.resolved_diameter(); n.validate().is_ok() })
                    })
                });
            (!ok).then_some(edit.id)
        }).collect();
        for id in &drop_ids {
            let _ = self.controls.take_setting(*id);
        }
        let _ = self.sync_phone_slider();
        !drop_ids.is_empty()
    }

    fn phone_rail_control(&self, setting_id: &str) -> ToolbarControl {
        if self.resolve_slider_field(ToolbarNumericBinding::BrushSize).is_some_and(|f| f.id == setting_id) { ToolbarControl::BrushSizeSlider } else { ToolbarControl::BrushStrengthSlider }
    }
    fn sync_phone_slider(&mut self) -> bool {
        let next = self.controls.active_settings.iter().rev().find_map(|e| e.phone_rail);
        if self.state.phone.slider == next {
            return false;
        }
        self.state.phone.slider = next;
        true
    }

    pub(super) fn drop_held_controls(&mut self) -> bool {
        if let Ok(released) = self.retire_controls(control_offers::RetireEnd::Finish, |s, e| {
            s.holds_live_brush(e)
                || matches!(e.owner, control_offers::Owner::Setting(key) if s.controls.setting(key).is_some_and(|a| {
                    matches!(a.kind, control_offers::SettingEditKind::Setting { .. }) && !s.is_preference_setting(&a.setting_id)
                }))
        }) && (released.regions != 0 || released.canvas_wake) {
            self.defer_publication(released);
        }
        !self.engine.live_edit_settle_pending()
    }

    pub(crate) fn dispatch_tool_setting_contact(&mut self, id: String, phase: ContactPhase, value: Option<f32>, gesture_id: u64, admitted_places: crate::control_offers::EditPlaces) -> GateResult<UiChange> {
        let tagged = Self::setting_contact_id(gesture_id);
        let active_key = self.controls.active_settings.iter()
            .find(|e| e.ring.is_none() && e.setting_id == id && tagged.map_or(e.legacy_zero, |cid| !e.legacy_zero && e.id == cid))
            .map(|e| e.id);
        match phase {
            ContactPhase::Down => {
                if id != "liquify_amount" && !self.tool_setting_offered(&id) && self.bound_setting(&id).is_none() { return Err("This setting is not used by the selected tool".into()); }
                let key = tagged.unwrap_or_else(|| ContactId::new(ZERO_SETTING_STREAM, std::num::NonZeroU64::new(self.edit_last_stroke.alloc_gesture_id()).unwrap()));
                let places = (!admitted_places.is_empty()).then_some(admitted_places);
                let result = self.begin_setting_edit(ControlSurface::Toolbar, id, key, value, tagged.is_none(), None, crate::control_offers::BarTap::default(), places);
                if let Some(cid) = tagged && !matches!(result, Err(GateError::Deferred)) { self.controls.record_contact(cid); }
                result
            }
            ContactPhase::Move => active_key.map_or_else(|| Ok(UiChange::default()), |key| self.step_setting_edit(key, false, value)),
            ContactPhase::Up => active_key.map_or_else(|| Ok(UiChange::default()), |key| self.step_setting_edit(key, true, value)),
            ContactPhase::Cancel => Ok(match active_key.map_or(0, |key| self.cancel_active_setting_edit(key)) { 0 => UiChange::default(), r => self.changed(r, true) }),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_setting_edit(&mut self, surface: ControlSurface, setting_id: String, id: ContactId, initial_value: Option<f32>, legacy_zero: bool, ring: Option<ActiveRing>, tap: crate::control_offers::BarTap, places: Option<crate::control_offers::EditPlaces>) -> GateResult<UiChange> {
        let places = places.unwrap_or_else(|| self.setting_places_for(&setting_id));
        let shown = self.shown_setting_value(&setting_id);
        let phone_rail = (surface == ControlSurface::PhoneRails)
            .then(|| shown.map(|before| (self.phone_rail_control(&setting_id), before, self.state.toolbar_context())))
            .flatten();
        let open_text_before = self.open_text_layer();
        let mut brush_sync = None;
        use crate::session::SettingRoute::*;
        let route = self.setting_route(&setting_id);
        let brush_target = match route {
            FigurePen(pen) => Some((pen, false, true)),
            Brush => Some((self.state.brush.preset, self.is_erasing(), false)),
            OutlineWidth | Liquify | Simplify | TextBend | TextSize | BalloonMargin | CorrectLine
            | DryingTime | Tonal | Region | SelectionBrush | Selection | Transform | Figure
            | Crop | RefineEdge | GuideLook | Ruler => None,
        };
        let (kind, mut change) = if route == OutlineWidth {
            let gid = self.edit_last_stroke.alloc_gesture_id();
            let (r, wake) = self.edit_selected_vector_width(initial_value, Some(ContactPhase::Down), gid)?.unwrap_or((regions::BRUSH, false));
            (SettingEditKind::VectorWidth { engine_gesture_id: gid }, self.changed(r, wake))
        } else if route == Liquify {
            self.liquify_contact(ContactPhase::Down)?;
            (SettingEditKind::Liquify, self.changed(regions::BRUSH | regions::COMMANDS, true))
        } else if let Some((preset, erasing, figure_outline)) = brush_target {
            if route == Brush { self.require_setting_offered(route, &setting_id)?; }
            if !figure_outline && self.brush_setting_amends_last_stroke(&setting_id) {
                let before_value = tool_settings::value(self.engine.configured_brush(), &setting_id).ok_or("This setting is not used by the selected tool")?;
                let target_generation = self.engine.live_edit_target_generation();
                let gid = self.edit_last_stroke.alloc_gesture_id();
                let before_values = Box::new(self.tools.values(preset));
                self.edit_last_stroke.outline = None;
                if let Some(v) = initial_value { self.move_live_brush_edit(preset, &setting_id, before_value, v, target_generation, gid)?; }
                (SettingEditKind::LiveBrush { preset, erasing, before_value, requested_value: initial_value, before_values, target_generation, engine_gesture_id: gid }, self.changed(regions::BRUSH, true))
            } else {
                let space = self.engine.document().composition().color.space;
                let base_brush = self.prepared_brush_in_for(preset, space, erasing)?;
                let range = if figure_outline { Some(NumericControl::outline_width()) } else { tool_settings::numeric_for(&base_brush, &setting_id) };
                let link_origin = (!figure_outline).then(|| self.brush_tip_link_origin(&base_brush, preset, &setting_id, Some(surface))).flatten();
                let (writes, tip_link) = match initial_value {
                    Some(v) => self.plan_brush_preview(None, preset, erasing, figure_outline, &setting_id, surface, link_origin, v)?,
                    None => (Vec::new(), None),
                };
                if let Some(v) = initial_value { self.note_brush_move_ui(&setting_id, v); brush_sync = Some((preset, erasing, places.tip_bit())); }
                let participated = !figure_outline && places.is_live_brush()
                    && self.working_write(Some(&setting_id), preset, erasing) != deferred_edits::WorkingWrite::Ordinary;
                (SettingEditKind::Brush(Box::new(BrushSettingPreview { preset, erasing, figure_outline, participated, range, link_origin, writes, tip_link })), UiChange::default())
            }
        } else {
            let start = self.capture_setting_start(route, &setting_id);
            let before_value = start.map(SettingStart::value).or(shown).unwrap_or(0.0);
            let change = match initial_value {
                Some(v) => { let (r, wake, _) = self.apply_tool_setting(setting_id.clone(), v, false)?; if r != 0 || wake { self.changed(r, wake) } else { UiChange::default() } }
                None => UiChange::default(),
            };
            (SettingEditKind::Setting { before_value, start }, change)
        };
        let is_live_brush = matches!(kind, SettingEditKind::LiveBrush { .. });
        let refresh_brush = matches!(kind, SettingEditKind::Brush(_)) || is_live_brush;
        self.controls.active_settings.push(ActiveSettingEdit { id, legacy_zero, ring, surface, setting_id, places, tap, phone_rail, kind, open_text_before });
        if is_live_brush { self.refresh_tools_inner(false); }
        if self.sync_phone_slider() && change.regions == 0 {
            change = self.changed(regions::BRUSH, false);
        }
        if let Some((preset, erasing, tip_mask)) = brush_sync {
            if let Err(err) = self.sync_brush_preview_display(preset, erasing, tip_mask) {
                let _ = self.controls.take_setting(id);
                let _ = self.sync_phone_slider();
                return Err(err.into());
            }
            let r = regions::BRUSH | if self.refresh_commands() { regions::COMMANDS } else { 0 };
            change = change.merged(self.changed(r, false));
        } else {
            let mut r = 0;
            if refresh_brush && self.brush_settings.is_some() { self.refresh_brush_settings(); r |= regions::BRUSH; }
            if self.refresh_commands() { r |= regions::COMMANDS; }
            if r != 0 { change = change.merged(self.changed(r, false)); }
        }
        Ok(change)
    }

    pub(crate) fn step_setting_edit(&mut self, key: ContactId, finish: bool, value: Option<f32>) -> GateResult<UiChange> {
        if !finish {
            let Some(v) = value else { return Ok(UiChange::default()); };
            let Some(edit) = self.controls.setting(key) else { return Ok(UiChange::default()); };
            let (setting_id, surface, places) = (edit.setting_id.clone(), edit.surface, edit.places);
            if let SettingEditKind::Brush(b) = &edit.kind {
                let (preset, erasing, figure_outline, link_origin) = (b.preset, b.erasing, b.figure_outline, b.link_origin);
                let (writes, tip_link) = self.plan_brush_preview(Some(key), preset, erasing, figure_outline, &setting_id, surface, link_origin, v)?;
                if let Some(ActiveSettingEdit { kind: SettingEditKind::Brush(b), .. }) = self.controls.setting_mut(key) && !writes.is_empty() {
                    (b.writes, b.tip_link) = (writes, tip_link);
                }
                self.note_brush_move_ui(&setting_id, v);
                self.sync_brush_preview_display(preset, erasing, places.tip_bit())?;
                let r = regions::BRUSH | if self.refresh_commands() { regions::COMMANDS } else { 0 };
                return Ok(self.changed(r, false));
            }
            return match &mut self.controls.setting_mut(key).unwrap().kind {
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
                SettingEditKind::LiveBrush { preset, before_value, requested_value, target_generation, engine_gesture_id, .. } => {
                    let (preset, before, prev, target, gid) = (*preset, *before_value, *requested_value, *target_generation, *engine_gesture_id);
                    *requested_value = Some(v);
                    if let Err(err) = self.acting_on(surface, |s| s.move_live_brush_edit(preset, &setting_id, before, v, target, gid)) {
                        if let Some(ActiveSettingEdit { kind: SettingEditKind::LiveBrush { requested_value, .. }, .. }) = self.controls.setting_mut(key) { *requested_value = prev; }
                        return Err(err.into());
                    }
                    Ok(self.changed(regions::BRUSH, true))
                }
                SettingEditKind::Setting { .. } => {
                    let is_step = self.is_step_setting(&setting_id);
                    let (mut r, wake, _) = self.acting_on(surface, |s| s.apply_tool_setting(setting_id, v, false))?;
                    if is_step && self.refresh_commands() { r |= regions::COMMANDS; }
                    Ok(if r != 0 || wake { self.changed(r, wake) } else { UiChange::default() })
                }
                SettingEditKind::Brush(_) => unreachable!(),
            };
        }
        let brush_commit = if let Some(edit) = self.controls.setting(key) && let SettingEditKind::Brush(b) = &edit.kind {
            let (preset, erasing, figure_outline, participated, link_origin, setting_id, surface, places) =
                (b.preset, b.erasing, b.figure_outline, b.participated, b.link_origin, edit.setting_id.clone(), edit.surface, edit.places);
            let saved = (b.writes.clone(), b.tip_link);
            let (writes, tip_link, err) = match value {
                Some(v) => match self.plan_brush_preview(Some(key), preset, erasing, figure_outline, &setting_id, surface, link_origin, v) {
                    Ok((w, l)) if !w.is_empty() => (w, l, None),
                    Ok(_) => (saved.0.clone(), saved.1, None),
                    Err(_) if !saved.0.is_empty() => (saved.0.clone(), saved.1, None),
                    Err(e) => (Vec::new(), None, Some(e)),
                },
                None => (saved.0.clone(), saved.1, None),
            };
            if err.is_none() && !writes.is_empty() && !self.workspace_read_only() && self.has_pending_brush_op() {
                let mut r = 0;
                if writes != saved.0 || tip_link != saved.1 {
                    if let Some(ActiveSettingEdit { kind: SettingEditKind::Brush(b), .. }) = self.controls.setting_mut(key) { (b.writes, b.tip_link) = (writes, tip_link); }
                    if let Some(v) = value { self.note_brush_move_ui(&setting_id, v); }
                    self.sync_brush_preview_display(preset, erasing, places.tip_bit())?;
                    r = regions::BRUSH | if self.refresh_commands() { regions::COMMANDS } else { 0 };
                }
                return if self.queue_outer_brush_end() { Ok(if r != 0 { self.changed(r, false) } else { UiChange::default() }) } else { Err(GateError::Deferred) };
            }
            if !writes.is_empty() { self.check_session_gate()?; }
            Some((preset, erasing, figure_outline, participated, writes, tip_link, err))
        } else {
            if let Some(edit) = self.controls.setting(key)
                && let SettingEditKind::LiveBrush { preset, before_value, requested_value, target_generation, engine_gesture_id, .. } = edit.kind
                && changes_preset(before_value, value.or(requested_value))
            {
                if !self.workspace_read_only() && self.has_pending_brush_op() {
                    let (setting_id, surface) = (edit.setting_id.clone(), edit.surface);
                    let mut changed = false;
                    if let Some(v) = value && requested_value.is_none_or(|prev| (v - prev).abs() > f32::EPSILON) {
                        if let Some(ActiveSettingEdit { kind: SettingEditKind::LiveBrush { requested_value: slot, .. }, .. }) = self.controls.setting_mut(key) { *slot = Some(v); }
                        if let Err(err) = self.acting_on(surface, |s| s.move_live_brush_edit(preset, &setting_id, before_value, v, target_generation, engine_gesture_id)) {
                            if let Some(ActiveSettingEdit { kind: SettingEditKind::LiveBrush { requested_value: slot, .. }, .. }) = self.controls.setting_mut(key) { *slot = requested_value; }
                            return Err(err.into());
                        }
                        changed = true;
                    }
                    return if self.queue_outer_brush_end() { Ok(if changed { self.changed(regions::BRUSH, true) } else { UiChange::default() }) } else { Err(GateError::Deferred) };
                }
                self.check_session_gate()?;
            }
            None
        };
        let Some(edit) = self.controls.take_setting(key) else { return Ok(UiChange::default()); };
        let cleared_rail = self.sync_phone_slider();
        if let Some((preset, erasing, figure_outline, participated, writes, tip_link, err)) = brush_commit {
            let tip_mask = edit.places.tip_bit();
            if let Some(err) = err { let _ = self.sync_brush_preview_display(preset, erasing, tip_mask); self.refresh_commands(); return Err(err.into()); }
            if writes.is_empty() {
                let mut r = if cleared_rail { regions::BRUSH } else { 0 };
                self.refresh_tools_inner(false);
                if self.brush_settings.is_some() { self.refresh_brush_settings(); r |= regions::BRUSH; }
                if self.refresh_commands() { r |= regions::COMMANDS; }
                return Ok(if r != 0 { self.changed(r, false) } else { UiChange::default() });
            }
            let mut single = self.tools.copy_preset(preset);
            for (id, v) in &writes {
                if let Err(e) = single.set_override_for(preset, id, *v, erasing, &self.state.localization) {
                    let _ = self.sync_brush_preview_display(preset, erasing, tip_mask);
                    return Err(e.into());
                }
            }
            self.mutate_session(|m| m.tools.install_preset_edits(preset, &single))?;
            if let Some(link) = tip_link { self.tip_link = Some(link); }
            if !figure_outline {
                let tip_image = writes.iter().find(|(id, _)| tool_settings::tip_image_of(id).is_some()).map(|(id, _)| id.clone());
                let keep_live = participated
                    || (edit.places.is_live_brush()
                        && self.working_write(Some(&edit.setting_id), preset, erasing) != deferred_edits::WorkingWrite::Ordinary);
                self.finish_brush_edit_post(preset, tip_image.as_deref(), true, !keep_live);
            }
            self.sync_brush_preview_display(preset, erasing, tip_mask)?;
            let r = regions::BRUSH | if self.refresh_commands() { regions::COMMANDS } else { 0 };
            return Ok(self.changed(r, false));
        }
        let mut out = match edit.kind {
            SettingEditKind::VectorWidth { engine_gesture_id } => {
                let (r, wake) = self.edit_selected_vector_width(value, Some(ContactPhase::Up), engine_gesture_id)?.unwrap_or((regions::BRUSH, false));
                self.changed(r, wake)
            }
            SettingEditKind::Liquify => {
                if !self.liquify_preview_active() {
                    if cleared_rail { self.changed(regions::BRUSH, false) } else { UiChange::default() }
                } else {
                    if let Some(v) = value { self.adjust_liquify(v)?; }
                    self.liquify_contact(ContactPhase::Up)?;
                    self.changed(regions::BRUSH | regions::COMMANDS | regions::DOCUMENT, true)
                }
            }
            SettingEditKind::LiveBrush { preset, erasing, before_value, requested_value, before_values, target_generation, engine_gesture_id, .. } => self.acting_on(edit.surface, |s| {
                s.finish_live_brush_edit(preset, erasing, &edit.setting_id, before_value, target_generation, value.or(requested_value), *before_values, engine_gesture_id)
            })?,
            SettingEditKind::Setting { start, .. } => {
                match value {
                    Some(v) => {
                        let is_step = self.is_step_setting(&edit.setting_id);
                        let (mut r, wake, _) = match self.acting_on(edit.surface, |s| s.apply_tool_setting(edit.setting_id.clone(), v, true)) {
                            Ok(applied) => applied,
                            Err(err) => { if is_step { let _ = self.restore_step_cursor(); } return Err(err); }
                        };
                        if self.preference_changed_from(start) {
                            self.request_settings_save()?;
                            r |= regions::HOST | regions::SETTINGS;
                        }
                        self.changed(r, wake)
                    }
                    None if self.is_step_setting(&edit.setting_id) => {
                        let r = self.settle_open_step() | if cleared_rail { regions::BRUSH } else { 0 };
                        if r != 0 { self.changed(r, false) } else { UiChange::default() }
                    }
                    None if edit.setting_id.starts_with("ruler_") && self.commit_ruler_preview(false)? => {
                        self.refresh_tools();
                        self.changed(regions::BRUSH | regions::DOCUMENT, true)
                    }
                    None => {
                        if self.preference_changed_from(start) {
                            self.request_settings_save()?;
                            self.changed(regions::BRUSH | regions::HOST | regions::SETTINGS, false)
                        } else if cleared_rail { self.changed(regions::BRUSH, false) } else { UiChange::default() }
                    }
                }
            }
            SettingEditKind::Brush(_) => unreachable!(),
        };
        if self.refresh_commands() { out = out.merged(self.changed(regions::COMMANDS, false)); }
        if cleared_rail && out.regions & regions::BRUSH == 0 { out = out.merged(self.changed(regions::BRUSH, false)); }
        Ok(out)
    }

    pub(crate) fn cancel_active_setting_edit(&mut self, key: ContactId) -> u32 {
        let Some(edit) = self.controls.take_setting(key) else { return 0; };
        let _ = self.sync_phone_slider();
        let mut r = match edit.kind {
            SettingEditKind::VectorWidth { engine_gesture_id } => {
                if self.cancel_vector_width_scrub_for(engine_gesture_id) { regions::BRUSH | regions::DOCUMENT } else { regions::BRUSH }
            }
            SettingEditKind::Liquify => { let _ = self.liquify_contact(ContactPhase::Cancel); regions::BRUSH | regions::COMMANDS }
            SettingEditKind::LiveBrush { preset, erasing, engine_gesture_id, .. } => {
                self.cancel_live_brush_edit(preset, erasing, engine_gesture_id);
                self.refresh_brush_settings();
                regions::BRUSH
            }
            SettingEditKind::Brush(b) => {
                let _ = self.sync_brush_preview_display(b.preset, b.erasing, edit.places.tip_bit());
                regions::BRUSH
            }
            SettingEditKind::Setting { before_value, .. } => {
                let preference = self.preference_setting(&edit.setting_id);
                if self.is_step_setting(&edit.setting_id) {
                    if self.refining_edge() { let _ = self.apply_tool_setting(edit.setting_id, before_value, false); } else { let _ = self.restore_step_cursor(); }
                    regions::BRUSH | regions::DOCUMENT
                } else if edit.setting_id.starts_with("ruler_") && self.cancel_ruler_preview() {
                    regions::BRUSH | regions::DOCUMENT
                } else {
                    let _ = self.apply_tool_setting(edit.setting_id, before_value, false);
                    regions::BRUSH | regions::DOCUMENT | if preference.is_some() { regions::SETTINGS } else { 0 }
                }
            }
        };
        if self.refresh_commands() { r |= regions::COMMANDS; }
        r
    }

    fn apply_transient_brush_settings(&mut self, edits: &[(String, f32)]) -> Result<(), String> {
        let next = edits.iter().try_fold(self.engine.configured_brush().clone(), |brush, (id, value)| {
            tool_settings::edit(&brush, id, *value, &self.state.localization)
        })?;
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
