//! The canvas action bar: the next steps for the object being edited, shown beside it.
#[path = "canvas_bar/settings.rs"]
mod settings;
pub(crate) use settings::brush_bar_key_id;
#[cfg(test)]
pub(crate) use settings::{resolve_selection_bar_entries, text_property_bar_id};
pub use settings::{BRUSH_GUIDES_SETTING_ID, CanvasBarFace, CanvasBarRow, CanvasBarSetting, ColorDotRole, ColorTrackKind, FittedBarRect, LevelsBarModel, LevelsMarker, LevelsMarkerRole, SELECTION_BAR_KEY, SettingsBarEntry, SettingsBarFit, fit_settings_bar_in, format_bar_count, is_bar_divider_id, is_settings_bar_key, nearest_settings_bar_position, option_setting_id, place_settings_bar, place_settings_bar_at, place_settings_bar_box, property_menu_id, resolve_bar_entries, setting_face, settings_bar_area, settings_bar_slot_area, tool_option_face, tool_option_icon};
pub(crate) use settings::{TWO_ROW_OUTER_PADDING, max_two_row_settings_bar_height};

use super::{text_convert::CONVERSIONS, *};
use layer_core::authored::SourceTarget;
use layer_core::{Point, Rect};
use serde::{Deserialize, Serialize};

pub const BRUSH_LOADING_SHOW_DELAY_NS: u64 = 400_000_000;
pub const LOADING_MIN_SHOWN_NS: u64 = 500_000_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BrushLoadingView {
    pub label: MessageId,
    pub progress: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarKind {
    Picker,
    Placement,
    Transform,
    Polygon,
    Selection,
    QuickMask,
    SelectionLayer,
    LayerMask,
    Guide,
    Crop,
    CloneSource,
    VectorPaths,
    VectorPoints,
    VectorSnap,
    Settings,
    RefineEdge,
}
impl CanvasBarKind {
    /// Kinds that keep their completion at the bottom edge while the bar is turned off.
    fn essential(self) -> bool {
        matches!(self, Self::Placement | Self::Transform | Self::Polygon | Self::Crop | Self::Picker | Self::RefineEdge)
    }
    pub(super) fn shortens(self) -> bool {
        matches!(self, Self::Transform | Self::Placement | Self::RefineEdge)
    }
    pub fn is_settings(self) -> bool {
        self == Self::Settings
    }
    pub fn slot(self) -> CanvasBarSlot {
        if self.is_settings() { CanvasBarSlot::Settings } else { CanvasBarSlot::Command }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarSlot {
    Command,
    Settings,
}

impl CanvasBarSlot {
    pub const ALL: [Self; 2] = [Self::Command, Self::Settings];
    pub fn is_settings(self) -> bool { self == Self::Settings }
    pub const fn control_surface(self) -> ControlSurface { if matches!(self, Self::Command) { ControlSurface::CanvasBar } else { ControlSurface::SettingsBar } }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarMode { #[default] Standard, Trial, KeepClear }

impl BarMode {
    pub const fn is_trial(self) -> bool { matches!(self, Self::Trial) }
    pub const fn is_keep_clear(self) -> bool { matches!(self, Self::KeepClear) }
    pub const fn fits_phone_sheet(self) -> bool { !matches!(self, Self::KeepClear) }
    pub const fn blocks_canvas(self) -> bool { !matches!(self, Self::KeepClear) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarPlacement {
    NearObject,
    BottomEdge,
    ToolSettings,
}

/// Identifies one bar presentation; edits from an older one are rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CanvasBarContext {
    pub generation: u64,
    pub kind: CanvasBarKind,
}

/// A bar item's dropdown. Hosts open it through `canvas_bar_choice_menu`
/// with this id; a host that ignores it runs the item's primary command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarMenu {
    Copy,
    Adjust,
    Mask,
    Refine,
    FromLayerOpacity,
    FromLayerMask,
    LoadSelection,
    ReplaceSelectionLayer,
    WarpGrid,
    EditShape,
    Symmetry,
    Perspective,
    Guides,
    EdgeView,
}
impl CanvasBarMenu {
    pub fn id(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::Adjust => "adjust",
            Self::Mask => "mask",
            Self::Refine => "refine",
            Self::FromLayerOpacity => "from_layer_opacity",
            Self::FromLayerMask => "from_layer_mask",
            Self::LoadSelection => "load_selection",
            Self::ReplaceSelectionLayer => "replace_selection_layer",
            Self::WarpGrid => "warp_grid",
            Self::EditShape => "edit_shape",
            Self::Symmetry => "symmetry",
            Self::Perspective => "perspective",
            Self::Guides => "guides",
            Self::EdgeView => "edge_view",
        }
    }
    pub fn label(self, localizer: &Localizer) -> std::sync::Arc<str> {
        localizer.text(match self {
            Self::Copy => MessageId::TOOLBAR_COPY_AND_CUT,
            Self::Adjust => MessageId::MENU_FILTER,
            Self::Mask => MessageId::TOOLBAR_MASK,
            Self::Refine => MessageId::TOOLBAR_REFINE,
            Self::FromLayerOpacity => MessageId::RESOURCES_COVERAGE_FROM_LAYER_OPACITY,
            Self::FromLayerMask => MessageId::RESOURCES_COVERAGE_FROM_LAYER_MASK,
            Self::LoadSelection => MessageId::MENU_LOAD_SELECTION,
            Self::ReplaceSelectionLayer => MessageId::TOOLBAR_REPLACE_SELECTION_LAYER,
            Self::WarpGrid => MessageId::TOOL_ACTION_GROUP_TRANSFORM_WARP_GRID,
            Self::EditShape => MessageId::TOOLBAR_EDIT_SHAPE,
            Self::Symmetry => MessageId::TOOL_RULERS_SYMMETRY,
            Self::Perspective => MessageId::TOOL_RULERS_PERSPECTIVE,
            Self::Guides => MessageId::TOOL_RULER_GUIDES,
            Self::EdgeView => MessageId::TOOLBAR_VIEW,
        })
    }
    pub fn icon(self) -> Option<&'static str> {
        match self {
            Self::Copy => Some("copy"),
            Self::Adjust => Some("add-filter"),
            Self::Mask => Some("mask"),
            Self::Refine => Some("feather"),
            Self::FromLayerOpacity => Some("opacity"),
            Self::FromLayerMask => Some("selection-new"),
            Self::LoadSelection => Some("selection-load"),
            Self::ReplaceSelectionLayer => Some("save-as"),
            Self::WarpGrid => Some("warp"),
            Self::Guides => Some("ruler-snap"),
            Self::EdgeView => Some("eye"),
            Self::EditShape | Self::Symmetry | Self::Perspective => None,
        }
    }
    /// The command a host that does not open the menu runs.
    fn primary(self) -> Option<CommandId> {
        match self {
            Self::Copy => Some(CommandId::CopySelectionToLayer),
            Self::Mask => Some(CommandId::MaskSelection),
            Self::Refine => Some(CommandId::FeatherSelection),
            Self::Guides => Some(CommandId::SnapRulers),
            Self::Adjust | Self::FromLayerOpacity | Self::FromLayerMask | Self::LoadSelection | Self::ReplaceSelectionLayer | Self::WarpGrid | Self::EditShape | Self::Symmetry | Self::Perspective | Self::EdgeView => None,
        }
    }
    /// Commands whose state the menu button shows.
    fn shown(self) -> &'static [CommandId] {
        match self {
            Self::WarpGrid => &WARP_GRIDS,
            Self::Copy | Self::Adjust | Self::Mask | Self::Refine | Self::FromLayerOpacity | Self::FromLayerMask | Self::LoadSelection | Self::ReplaceSelectionLayer | Self::EditShape | Self::Symmetry | Self::Perspective | Self::Guides | Self::EdgeView => &[],
        }
    }
}

const WARP_GRIDS: [CommandId; 3] = [CommandId::WarpGridThree, CommandId::WarpGridFour, CommandId::WarpGridFive];
const TURNS: [CommandId; 3] = [CommandId::TransformFlipVertical, CommandId::TransformRotateLeft, CommandId::TransformRotateRight];
const CLONE_MORE: [CommandId; 2] = [CommandId::CloneFlipVertical, CommandId::CloneResetOffset];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CanvasBarItem {
    /// The primary command, or for a menu without one, an empty choice named
    /// by the menu id.
    pub option: ToolOption,
    /// Short text shown beside the icon where space allows.
    pub label: std::sync::Arc<str>,
    /// The step that finishes the edit, drawn in the accent color.
    pub accent: bool,
    pub menu: Option<CanvasBarMenu>,
    /// The menu's icon, for hosts that draw a menu item as a menu button.
    pub icon: Option<&'static str>,
    /// The host shows the icon alone; `label` then names a menu in its
    /// tooltip and accessibility label.
    pub icon_only: bool,
    /// A divider precedes the item.
    pub separated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting: Option<CanvasBarSetting>,
    #[serde(skip)]
    pub(crate) reset_plan: Option<control_offers::ResetPlan>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CanvasBarMenuId {
    Named(CanvasBarMenu),
    Choice(&'static str),
    Property(u64),
    More,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarEditorGroup {
    TransformPosition,
    TransformScale,
    TransformRotation,
    TransformSkew,
    CropSize,
    CropAngle,
    PathWidth,
    GuideGrid,
    GuideAngle,
    GuideLook,
    EdgeSize,
    EdgeWidth,
}

impl CanvasBarEditorGroup {
    pub fn label(self, localizer: &Localizer) -> std::sync::Arc<str> {
        localizer.text(match self {
            Self::TransformPosition => MessageId::TOOL_CONTROL_GROUP_POSITION,
            Self::TransformScale => MessageId::TOOL_CONTROL_GROUP_SCALE,
            Self::TransformRotation => MessageId::TOOL_CONTROL_GROUP_ROTATION,
            Self::TransformSkew => MessageId::TOOL_CONTROL_GROUP_SKEW,
            Self::CropSize => MessageId::TOOL_CONTROL_GROUP_SIZE,
            Self::CropAngle => MessageId::TOOL_CONTROL_CROP_STRAIGHTEN,
            Self::PathWidth => MessageId::RESOURCES_PATH_WIDTH,
            Self::GuideGrid => MessageId::TOOL_PERSPECTIVE_GRID,
            Self::GuideAngle => MessageId::TOOL_CONTROL_TRANSFORM_ANGLE,
            Self::GuideLook => MessageId::SETTINGS_PAGE_APPEARANCE,
            Self::EdgeSize => MessageId::TOOL_CONTROL_SELECTION_BRUSH_SIZE,
            Self::EdgeWidth => MessageId::TOOL_CONTROL_EDGE_WIDTH,
        })
    }

    pub fn title<'a>(self, setting_labels: impl IntoIterator<Item = &'a str>, localizer: &Localizer) -> std::sync::Arc<str> {
        if self == Self::GuideAngle {
            let names: Vec<_> = setting_labels.into_iter().collect();
            if !names.is_empty() { return names.join(", ").into(); }
        }
        self.label(localizer)
    }

    pub fn setting_ids(self) -> &'static [&'static str] {
        match self {
            Self::TransformPosition => &["transform_x", "transform_y"],
            Self::TransformScale => &["transform_width", "transform_height"],
            Self::TransformRotation => &["transform_angle"],
            Self::TransformSkew => &["transform_skew"],
            Self::CropSize => &["crop_width", "crop_height"],
            Self::CropAngle => &["crop_angle"],
            Self::PathWidth => &["size"],
            Self::GuideGrid => &["ruler_grid_size"],
            Self::GuideAngle => &["ruler_angle", "ruler_lens", "ruler_turn", "ruler_bend"],
            Self::GuideLook => &[super::rulers::GUIDE_OPACITY, super::rulers::GUIDE_THICKNESS, super::rulers::GUIDE_LINES],
            Self::EdgeSize => &[super::refine_edge::EDGE_SIZE],
            Self::EdgeWidth => &[super::refine_edge::EDGE_WIDTH],
        }
    }

    pub fn option_ids(self) -> &'static [&'static str] {
        match self {
            Self::TransformPosition => &["transform-reference"],
            Self::GuideGrid => &["perspective-grid", "perspective-grid-square", "perspective-grid-snap"],
            Self::GuideLook => &[super::rulers::GUIDE_COLOR],
            _ => &[],
        }
    }

    pub fn for_bar_kind(kind: CanvasBarKind) -> &'static [Self] {
        match kind {
            CanvasBarKind::Transform | CanvasBarKind::Placement => &[
                Self::TransformPosition,
                Self::TransformScale,
                Self::TransformRotation,
                Self::TransformSkew,
            ],
            CanvasBarKind::Crop => &[Self::CropSize, Self::CropAngle],
            CanvasBarKind::RefineEdge => &[Self::EdgeSize, Self::EdgeWidth],
            CanvasBarKind::VectorPaths | CanvasBarKind::VectorPoints => &[Self::PathWidth],
            CanvasBarKind::Guide => &[Self::GuideGrid, Self::GuideAngle, Self::GuideLook],
            _ => &[],
        }
    }

    pub fn offered_in(self, state: &UiState) -> bool {
        self.setting_ids().iter().any(|id| state.tool_settings.iter().any(|s| s.id == *id))
            || self.option_ids().iter().any(|id| state.tool_extra.iter().any(|o| matches!(
                o,
                ToolOption::Choice { id: oid, .. } | ToolOption::Checklist { id: oid, .. } | ToolOption::Button { id: oid, .. } if oid == id
            )))
    }

    pub fn matches_row(self, row: &crate::ToolPanelRow) -> bool {
        match row {
            crate::ToolPanelRow::Number(n) => self.setting_ids().contains(&n.setting.id),
            crate::ToolPanelRow::Option(ToolOption::Choice { id, .. } | ToolOption::Checklist { id, .. } | ToolOption::Button { id, .. }, _) => {
                self.option_ids().contains(id)
            }
            crate::ToolPanelRow::Grid { choice: ToolOption::Choice { id, .. }, numbers, .. } => {
                self.option_ids().contains(id)
                    || numbers.iter().any(|n| self.setting_ids().contains(&n.setting.id))
            }
            _ => false,
        }
    }

    pub fn offered_in_panel(self, panel: &crate::ToolPanelView) -> bool {
        panel.rows.iter().any(|row| self.matches_row(row))
    }
}

pub struct CanvasBarDropdown<'a> {
    pub menu: CanvasBarMenuId,
    pub label: &'a str,
    pub caption: &'a str,
    pub tooltip: &'a str,
    pub icon: Option<&'static str>,
    pub enabled: bool,
}

impl CanvasBarItem {
    pub fn plain(option: ToolOption, label: std::sync::Arc<str>) -> Self {
        Self { option, label, accent: false, menu: None, icon: None, icon_only: false, separated: false, menu_enabled: None, setting: None, reset_plan: None }
    }

    pub fn is_caption(&self) -> bool {
        self.setting.as_ref().is_some_and(|setting| setting.face == CanvasBarFace::Caption)
    }

    pub(crate) fn with_setting(mut self, id: &str, face: CanvasBarFace, row: CanvasBarRow) -> Self {
        self.setting = Some(CanvasBarSetting { id: id.into(), face, row, dot_roles: Vec::new() });
        self
    }

    pub(crate) fn with_reset_plan(mut self, plan: Option<control_offers::ResetPlan>) -> Self {
        self.reset_plan = plan;
        self
    }

    pub(crate) fn with_dot_roles(mut self, dot_roles: Vec<ColorDotRole>) -> Self {
        if let Some(setting) = self.setting.as_mut() {
            setting.dot_roles = dot_roles;
        }
        self
    }

    pub fn color_dot_role(&self, index: usize) -> ColorDotRole {
        self.setting
            .as_ref()
            .and_then(|setting| setting.dot_roles.get(index).copied())
            .unwrap_or(ColorDotRole::Neutral)
    }

    pub(crate) fn from_item(id: &'static str, item: ToolSetItem, icon_only: bool, accent: bool) -> Self {
        let icon = (!item.icon.is_empty()).then_some(item.icon);
        Self {
            label: if icon_only { "".into() } else { item.label.clone() },
            option: ToolOption::Choice {
                id, label: item.label.clone(), segmented: true, labeled: false,
                columns: None, beside: None, before: None, heading: None, reset: None, items: vec![item],
            },
            accent, menu: None, icon, icon_only, separated: false, menu_enabled: None, setting: None, reset_plan: None,
        }
    }

    pub fn dropdown(&self) -> Option<CanvasBarDropdown<'_>> {
        self.dropdown_in(false)
    }

    pub fn both_choices(&self, l: &Localizer) -> Option<String> {
        let ToolOption::Choice { items, .. } = &self.option else { return None };
        let mut on = items.iter().filter(|item| item.selected);
        Some(effects::summary_pair(&on.next()?.label, &on.next()?.label, l))
    }

    pub fn dropdown_in(&self, include_segmented: bool) -> Option<CanvasBarDropdown<'_>> {
        if let Some(menu) = self.menu {
            let (base_enabled, tooltip) = match &self.option {
                ToolOption::Action { state, .. } => (state.enabled, state.disabled_reason.as_deref().unwrap_or(&self.label)),
                _ => (true, self.label.as_ref()),
            };
            let enabled = self.menu_enabled.unwrap_or(base_enabled);
            let tooltip = if enabled { self.label.as_ref() } else { tooltip };
            return Some(CanvasBarDropdown {
                menu: CanvasBarMenuId::Named(menu), label: &self.label, caption: &self.label, tooltip,
                icon: self.icon.or_else(|| menu.icon()), enabled,
            });
        }
        match &self.option {
            ToolOption::Choice { id, label, segmented, items, .. } if include_segmented || !segmented => {
                let selected = items.iter().find(|item| item.selected);
                let word_only = !segmented && self.setting.as_ref().is_some_and(|s| s.face == CanvasBarFace::ChoiceWord);
                let fallback = if self.label.is_empty() { label.as_ref() } else { self.label.as_ref() };
                let caption = if (*id == "perspective-face" && items.first().is_some_and(|first| first.selected))
                    || *id == super::text_balloon::BALLOON_MARGIN_CHOICE
                {
                    fallback
                } else {
                    selected.map_or(fallback, |item| item.label.as_ref())
                };
                Some(CanvasBarDropdown {
                    menu: CanvasBarMenuId::Choice(id), label, tooltip: label, caption,
                    icon: if word_only { None } else { selected.map(|item| item.icon).filter(|icon| !icon.is_empty()).or(self.icon) },
                    enabled: items.iter().any(|item| item.enabled),
                })
            }
            ToolOption::Checklist { id, label, items, .. } => Some(CanvasBarDropdown {
                menu: CanvasBarMenuId::Choice(id), label, caption: label, tooltip: label,
                icon: self.icon, enabled: items.iter().any(|item| item.enabled),
            }),
            ToolOption::Property { layer, control, .. } if !control.is_picker() => match &control.kind {
                PropertyKind::Choice { options } => {
                    let selected = match control.value { layer_core::EffectValue::Choice(i) => i as usize, _ => 0 };
                    let caption = options.get(selected).or_else(|| options.first()).map_or(control.label.as_str(), |s| s.as_ref());
                    Some(CanvasBarDropdown {
                        menu: CanvasBarMenuId::Property(property_menu_id(*layer, &control.key)),
                        label: &control.label,
                        caption,
                        tooltip: &control.label,
                        icon: None,
                        enabled: !control.disabled && !options.is_empty(),
                    })
                }
                _ => None,
            },
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CanvasBarView {
    pub context: CanvasBarContext,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<std::sync::Arc<str>>,
    #[serde(default)]
    pub mode: BarMode,
    pub label: Option<String>,
    /// Priority order; trailing items overflow into More.
    pub items: Vec<CanvasBarItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<SettingsBarEntry>,
    /// Apply, Cancel and similar exits, shown after More and never overflowed.
    pub completion: Vec<CanvasBarItem>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub resettable: bool,
    pub placement: CanvasBarPlacement,
    /// Document-space bounds of the object, `[min_x, min_y, max_x, max_y]`.
    pub anchor: Option<[f32; 4]>,
}

pub struct CanvasBarActionState<'a> {
    pub enabled: bool,
    pub tooltip: &'a str,
}

impl CanvasBarItem {
    pub fn is_enabled(&self) -> bool {
        if let Some(enabled) = self.menu_enabled {
            return enabled;
        }
        match &self.option {
            ToolOption::Property { control, .. } | ToolOption::Gradient(control) => !control.disabled,
            ToolOption::Action { state, .. } => state.enabled,
            ToolOption::Button { item, .. } => item.enabled,
            ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => items.is_empty() || items.iter().any(|c| c.enabled),
            ToolOption::Levels(model) => model.enabled(),
            ToolOption::Numeric(_) | ToolOption::Range { .. } => true,
        }
    }

    pub(crate) fn action_state(&self, action: &UiAction) -> Option<CanvasBarActionState<'_>> {
        match &self.option {
            ToolOption::Action { state, .. } if matches!(action, UiAction::Invoke { command } if *command == state.id) =>
                Some(CanvasBarActionState { enabled: state.enabled, tooltip: state.disabled_reason.as_deref().unwrap_or(&state.tooltip) }),
            ToolOption::Choice { items, .. } | ToolOption::Checklist { items, .. } => items.iter()
                .find(|choice| &choice.action == action)
                .map(|choice| CanvasBarActionState { enabled: choice.enabled, tooltip: choice.disabled_reason.as_deref().unwrap_or(&choice.label) }),
            _ => None,
        }
    }
}

impl CanvasBarView {
    pub fn is_trial(&self) -> bool {
        self.mode.is_trial()
    }

    pub fn stays_in_zen(&self) -> bool {
        self.mode.is_keep_clear() || (self.mode.is_trial() && self.key.is_none())
    }

    pub fn has_drawer(&self) -> bool {
        self.key.as_deref().is_some_and(is_settings_bar_key) && self.entries.iter().any(|entry| entry.item.is_some())
    }

    pub fn drawer_title(&self, localizer: &Localizer) -> std::borrow::Cow<'_, str> {
        if let Some(label) = self.label.as_deref() {
            return std::borrow::Cow::Borrowed(label);
        }
        let msg = if self.context.kind == CanvasBarKind::Selection {
            MessageId::COMMANDS_SELECTION
        } else {
            MessageId::WORKSPACE_PANEL_TOOL_SETTINGS
        };
        std::borrow::Cow::Owned(localizer.text(msg).to_string())
    }

    pub fn overflow_line_index(&self, is_placed: impl Fn(&str) -> bool) -> Option<usize> {
        let mut last_placed = None;
        let mut saw_missing = false;
        for (vis_idx, entry) in self.entries.iter().filter(|e| e.in_list()).enumerate() {
            if entry.is_divider() || !entry.visible {
                continue;
            }
            if is_placed(&entry.id) {
                if saw_missing {
                    return None;
                }
                last_placed = Some(vis_idx);
            } else {
                saw_missing = true;
            }
        }
        saw_missing.then(|| last_placed.map_or(0, |idx| idx + 1))
    }

    pub fn move_entry(&self, from: usize, to: usize) -> Option<UiAction> {
        let key = self.key.as_deref()?;
        if from == to {
            return None;
        }
        let full = |vis| self.entries.iter().enumerate().filter(|(_, e)| e.in_list()).nth(vis).map(|(i, _)| i);
        let (from_full, to_full) = (full(from)?, full(to)?);
        let mut entries: Vec<_> = self.entries.iter().map(|e| BarEntry { id: e.id.clone(), visible: e.visible }).collect();
        let moved = entries.remove(from_full);
        entries.insert(to_full, moved);
        Some(UiAction::Customize {
            action: CustomizationAction::SetBarSettings { key: key.to_owned(), entries },
        })
    }

    pub fn add_divider(&self, before_item_idx: usize) -> Option<(String, UiAction)> {
        let key = self.key.as_deref().filter(|&k| k == SELECTION_BAR_KEY)?;
        let target_id = self.items.get(before_item_idx)?.setting_id()?;
        let insert_pos = self.entries.iter().position(|e| e.id == target_id)?;
        let id = (0u32..)
            .map(|n| format!("divider/{n}"))
            .find(|candidate| !self.entries.iter().any(|e| e.id == *candidate))?;
        let mut entries: Vec<_> = self.entries.iter().map(|e| BarEntry { id: e.id.clone(), visible: e.visible }).collect();
        entries.insert(insert_pos, BarEntry { id: id.clone(), visible: true });
        Some((id, UiAction::Customize {
            action: CustomizationAction::SetBarSettings { key: key.to_owned(), entries },
        }))
    }

    pub fn remove_divider(&self, id: &str) -> Option<UiAction> {
        let key = self.key.as_deref().filter(|&k| k == SELECTION_BAR_KEY)?;
        if !is_bar_divider_id(id) || !self.entries.iter().any(|e| e.id == id) {
            return None;
        }
        let entries = self.entries.iter().filter(|e| e.id != id)
            .map(|e| BarEntry { id: e.id.clone(), visible: e.visible }).collect();
        Some(UiAction::Customize {
            action: CustomizationAction::SetBarSettings { key: key.to_owned(), entries },
        })
    }

    pub(crate) fn action(&self, shown: usize, action: &UiAction) -> Option<CanvasBarActionState<'_>> {
        self.items.iter().take(shown).chain(&self.completion).find_map(|item| item.action_state(action))
    }
}

/// Short labels for commands that appear on the bar; empty shows the icon alone.
pub(crate) fn short_label(command: CommandId, localizer: &Localizer) -> std::sync::Arc<str> {
    localizer.text(match command {
        CommandId::WarpGridThree => MessageId::TOOLBAR_3_3,
        CommandId::WarpGridFour => MessageId::TOOLBAR_4_4,
        CommandId::WarpGridFive => MessageId::TOOLBAR_5_5,
        CommandId::TransformFlipHorizontal
        | CommandId::TransformFlipVertical
        | CommandId::TransformRotateLeft
        | CommandId::TransformRotateRight
        | CommandId::TransformSnapping
        | CommandId::TransformUniform
        | CommandId::TransformPerspective
        | CommandId::WarpSelectPoints
        | CommandId::ApplyTransform
        | CommandId::CancelTransform
        | CommandId::ScaleRotate
        | CommandId::FillSelection
        | CommandId::ClearSelected
        | CommandId::InvertSelection
        | CommandId::Deselect
        | CommandId::RefineEdge
        | CommandId::FillSelectionMask
        | CommandId::ClearSelectionMask
        | CommandId::SaveSelectionLayer
        | CommandId::InvertSelectionLayer
        | CommandId::InvertLayerMask
        | CommandId::LayerMaskEnabled
        | CommandId::RemoveSelectionPoint
        | CommandId::CancelSelection
        | CommandId::CancelPath
        | CommandId::CompleteSelection
        | CommandId::FinishPath
        | CommandId::DeleteRuler
        | CommandId::SnapRulers
        | CommandId::PauseRuler
        | CommandId::CenterRuler
        | CommandId::PlacementOriginalSize
        | CommandId::DuplicateVectorPaths => return "".into(),
        CommandId::LoadSelectionLayer => MessageId::TOOLBAR_LOAD,
        CommandId::ApplyLayerMask => MessageId::TOOLBAR_APPLY_MASK,
        CommandId::GrowSelection => MessageId::TOOLBAR_GROW,
        CommandId::BendText => MessageId::TEXT_BEND,
        CommandId::DistortText => MessageId::COMMAND_TRANSFORM_DISTORT,
        CommandId::FlipTextSide => MessageId::TEXT_FLIP_SIDE,
        CommandId::ShrinkSelection => MessageId::TOOLBAR_SHRINK,
        CommandId::FeatherSelection => MessageId::TOOLBAR_FEATHER,
        CommandId::BorderSelection => MessageId::TOOLBAR_BORDER,
        CommandId::SmoothSelection => MessageId::TOOLBAR_SMOOTH,
        CommandId::TransformSelectionOutline => MessageId::TOOLBAR_TRANSFORM_OUTLINE,
        CommandId::CropRatioFree => MessageId::TOOLBAR_FREE,
        CommandId::CropRatioOriginal => MessageId::TOOLBAR_ORIGINAL,
        CommandId::CropRatioSquare | CommandId::FigureSquare => MessageId::TOOLBAR_1_1,
        CommandId::CropRatioFourFive => MessageId::TOOLBAR_4_5,
        CommandId::CropRatioTwoThree => MessageId::TOOLBAR_2_3,
        CommandId::CropRatioFiveSeven => MessageId::TOOLBAR_5_7,
        CommandId::CropRatioSixteenNine => MessageId::TOOLBAR_16_9,
        CommandId::CropSwapOrientation => return "".into(),
        CommandId::CropFitContent => MessageId::TOOLBAR_FIT_CONTENT,
        CommandId::StraightenToGuide => MessageId::TOOLBAR_STRAIGHTEN,
        CommandId::EdgeRefine => MessageId::TOOLBAR_EDGE_REFINE,
        CommandId::EdgeKeep => MessageId::TOOLBAR_EDGE_KEEP,
        CommandId::EdgeRemove => MessageId::TOOLBAR_EDGE_REMOVE,
        CommandId::EdgeViewOriginal => MessageId::TOOLBAR_EDGE_VIEW_ORIGINAL,
        CommandId::EdgeViewOverlay => MessageId::TOOLBAR_EDGE_VIEW_OVERLAY,
        CommandId::EdgeViewBelow => MessageId::TOOLBAR_EDGE_VIEW_BELOW,
        CommandId::EdgeViewBlack => MessageId::TOOLBAR_EDGE_VIEW_BLACK,
        CommandId::EdgeViewWhite => MessageId::TOOLBAR_EDGE_VIEW_WHITE,
        CommandId::EdgeViewMask => MessageId::TOOLBAR_EDGE_VIEW_MASK,
        CommandId::CloneAligned => MessageId::TOOLBAR_ALIGNED,
        CommandId::CloneFlipHorizontal | CommandId::CloneFlipVertical => return "".into(),
        _ => return command.localized_label(localizer),
    })
}

#[derive(Clone, PartialEq)]
enum CanvasBarCaption {
    Message(MessageId),
    Editing { message: MessageId, name: std::sync::Arc<str> },
    Layers(usize),
    Name(std::sync::Arc<str>),
}
impl CanvasBarCaption {
    fn resolve(&self, localizer: &Localizer) -> String {
        let mut args = crate::localization::FluentArgs::new();
        let message = match self {
            Self::Message(message) => return localizer.text(*message).to_string(),
            Self::Name(name) => return name.to_string(),
            Self::Editing { message, name } => {
                args.set("name", name.as_ref());
                *message
            }
            Self::Layers(count) => {
                args.set("count", *count as i64);
                MessageId::TOOLBAR_LAYER_COUNT
            }
        };
        localizer.format(message, &args)
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct CanvasBarKey {
    sample_width: Option<u32>,
    language: UiLanguage,
    visible: bool,
    kind: CanvasBarKind,
    toolbar: ToolbarContext,
    transaction: u64,
    guide: Option<layer_core::PortableId>,
    symmetry: Option<(layer_core::SymmetryMode, u8)>,
    perspective: Option<layer_core::PerspectivePreset>,
    perspective_pick: Option<PerspectivePick>,
    ellipse_flags: [bool; 2],
    snap_choice: Option<(u64, usize)>,
    label: Option<CanvasBarCaption>,
    narrow: bool,
    anchor: Option<[f32; 4]>,
    flags: Vec<(CommandId, bool, bool, Option<std::sync::Arc<str>>)>,
    edits_text: Option<bool>,
    balloon: Option<(super::text_balloon::BalloonFitChoice, u32, u32, bool, bool)>,
    in_vector_group: bool,
    selection_bar: Option<(Vec<SettingsBarEntry>, Vec<CanvasBarItem>, bool)>,
}

#[derive(Clone, PartialEq, Eq)]
struct PerspectivePick {
    point: Option<usize>,
    line: Option<usize>,
    locked: layer_core::PerspectiveOff,
    lines: usize,
    room: bool,
    fisheye: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct FilterBarKey {
    serial: u64,
    plan_generation: u64,
    page: Option<String>,
    bw_channel: u8,
    editor_epoch: u64,
    properties_generation: u64,
    saved_hash: u64,
    candidate_revision: u64,
}

impl FilterBarKey {
    fn from_trial<R: CanvasRenderer>(session: &UiSession<R>) -> Option<Self> {
        let trial = session.filter_trial.as_ref()?;
        Some(Self {
            serial: trial.serial,
            plan_generation: trial.plan_generation,
            page: trial.properties.page.clone(),
            bw_channel: trial.bw_channel,
            editor_epoch: trial.editor.epoch,
            properties_generation: trial.properties_generation,
            saved_hash: Self::saved_hash(session, trial.program_id()),
            candidate_revision: trial.candidate.revision,
        })
    }

    fn saved_hash<R: CanvasRenderer>(session: &UiSession<R>, program_id: &str) -> u64 {
        let Some(saved) = session.state.workspace.layout.bar_settings.iter()
            .find_map(|(k, entries)| k.strip_prefix("filter/").filter(|&id| id == program_id).map(|_| entries.as_slice()))
        else {
            return 0;
        };
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hash = DefaultHasher::new();
        saved.len().hash(&mut hash);
        for entry in saved {
            (&entry.id, entry.visible).hash(&mut hash);
        }
        hash.finish().max(1)
    }

    fn matches_structure<R: CanvasRenderer>(&self, session: &UiSession<R>) -> bool {
        let Some(trial) = session.filter_trial.as_ref() else { return false };
        self.serial == trial.serial
            && self.plan_generation == trial.plan_generation
            && self.page.as_deref() == trial.properties.page.as_deref()
            && self.bw_channel == trial.bw_channel
            && self.editor_epoch == trial.editor.epoch
            && self.properties_generation == trial.properties_generation
            && self.saved_hash == Self::saved_hash(session, trial.program_id())
    }

    fn same_context(&self, other: &Self) -> bool {
        self.serial == other.serial
            && self.plan_generation == other.plan_generation
            && self.page == other.page
            && self.bw_channel == other.bw_channel
            && self.editor_epoch == other.editor_epoch
    }
}

#[derive(Clone, PartialEq)]
struct SettingsBarKey {
    key: Option<String>,
    language: UiLanguage,
    toolbar: ToolbarContext,
    trial: Option<FilterBarKey>,
    visible: Vec<CanvasBarSetting>,
    measure_hash: u64,
}

fn settings_measure_hash<'a>(items: impl IntoIterator<Item = &'a CanvasBarItem>) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    for item in items {
        let label = (!item.is_caption()).then_some(&item.label);
        (&item.setting, label, item.menu, item.icon.is_some(), item.icon_only, item.separated, item.accent).hash(&mut hash);
        match &item.option {
            ToolOption::Numeric(f) => {
                (f.id, &f.label, f.numeric.min.to_bits(), f.numeric.max.to_bits(), f.numeric.digits, f.numeric.scale.to_bits(), &f.numeric.unit, &f.numeric.endpoint_labels).hash(&mut hash);
            }
            ToolOption::Range { id, label, bounds } => {
                (id, label).hash(&mut hash);
                for f in bounds {
                    (f.id, f.numeric.min.to_bits(), f.numeric.max.to_bits(), f.numeric.digits, f.numeric.scale.to_bits(), &f.numeric.unit, &f.numeric.endpoint_labels).hash(&mut hash);
                }
            }
            ToolOption::Choice { id, label, segmented, items, .. } => {
                (id, label, segmented, items.len()).hash(&mut hash);
                for choice in items {
                    (&choice.label, choice.icon).hash(&mut hash);
                }
            }
            ToolOption::Checklist { id, label, .. } => (id, label).hash(&mut hash),
            ToolOption::Button { id, item, .. } => (id, &item.label, item.icon).hash(&mut hash),
            ToolOption::Action { state, checkable, menu } => (state.id, &state.label, state.icon, checkable, menu.is_some()).hash(&mut hash),
            ToolOption::Gradient(control) => (&control.key, &control.label).hash(&mut hash),
            ToolOption::Property { control, .. } => {
                (&control.key, &control.label, control.is_picker()).hash(&mut hash);
                match &control.kind {
                    PropertyKind::Number { numeric } => {
                        (numeric.min.to_bits(), numeric.max.to_bits(), numeric.digits, numeric.scale.to_bits(), &numeric.unit, &numeric.endpoint_labels).hash(&mut hash);
                    }
                    PropertyKind::Choice { options } => {
                        options.len().hash(&mut hash);
                        for opt in options.iter() { opt.hash(&mut hash); }
                    }
                    PropertyKind::Toggle => 1u8.hash(&mut hash),
                    PropertyKind::Color { opaque } => (2u8, opaque).hash(&mut hash),
                    PropertyKind::Gradient => 3u8.hash(&mut hash),
                    PropertyKind::Curve => 4u8.hash(&mut hash),
                    PropertyKind::Action { .. } => 5u8.hash(&mut hash),
                }
            }
            ToolOption::Levels(model) => {
                for marker in model.markers() {
                    (&marker.key, &marker.label).hash(&mut hash);
                }
            }
        }
    }
    hash.finish()
}

#[derive(Default)]
pub(super) struct CanvasBarSlotState {
    generation: u64,
    hides: u32,
    measure: Option<CanvasBarMeasure>,
    geometry: Option<CanvasBarGeometry>,
    presentation: Option<CanvasBarPresentation>,
    fit: Option<SettingsBarFit>,
    suppressed: bool,
}
impl CanvasBarSlotState {
    pub(super) fn measured_when_ready<T>(&self, prepare: impl FnOnce(&CanvasBarMeasure) -> T) -> Option<T> {
        if self.suppressed { None } else { self.measure.as_ref().map(prepare) }
    }

    fn hold(&self) -> Option<u32> {
        self.presentation.map(|p| p.hold)
    }

    fn clear(&mut self) -> bool {
        let had = self.presentation.is_some();
        self.measure = None;
        self.geometry = None;
        self.presentation = None;
        self.fit = None;
        self.suppressed = false;
        had
    }
}

#[derive(Default)]
pub(super) struct CanvasBarState {
    pub(super) command: CanvasBarSlotState,
    pub(super) settings: CanvasBarSlotState,
    key: Option<CanvasBarKey>,
    settings_key: Option<SettingsBarKey>,
    selection: Option<(layer_core::Selection, Option<[f32; 4]>)>,
    tool: Option<LayerCanvasTool>,
    armed: bool,
    history: bool,
}
impl CanvasBarState {
    pub(super) fn slot(&self, slot: CanvasBarSlot) -> &CanvasBarSlotState {
        match slot { CanvasBarSlot::Command => &self.command, CanvasBarSlot::Settings => &self.settings }
    }

    pub(super) fn slot_mut(&mut self, slot: CanvasBarSlot) -> &mut CanvasBarSlotState {
        match slot { CanvasBarSlot::Command => &mut self.command, CanvasBarSlot::Settings => &mut self.settings }
    }

    pub(super) fn history_step(&mut self) {
        self.history = true;
    }
}

fn same_selection(a: &layer_core::Selection, b: &layer_core::Selection) -> bool {
    let shape = match (&a.shape, &b.shape) {
        (layer_core::SelectionShape::Contours(a), layer_core::SelectionShape::Contours(b)) => a.same_owner(b),
        (layer_core::SelectionShape::Pixels(a), layer_core::SelectionShape::Pixels(b)) => std::sync::Arc::ptr_eq(a, b),
        _ => false,
    };
    shape && a.affine.0.map(f32::to_bits) == b.affine.0.map(f32::to_bits) && a.inverted == b.inverted
}

#[derive(Clone, Copy, PartialEq)]
enum PlanItem {
    Command(CommandId),
    Menu(CanvasBarMenu),
    /// A command shown as a plain button with its own label.
    Button(CommandId, MessageId),
    RulerToggle(&'static str, MessageId, RulerAction, bool),
    EditText,
    BalloonAddTail,
    BalloonFit,
    BalloonMargin,
    LeaveVectorGroup,
    Divider,
}
impl PlanItem {
    /// The commands whose published state the item shows.
    fn commands(self) -> impl Iterator<Item = CommandId> {
        let (primary, shown) = match self {
            Self::Command(id) | Self::Button(id, _) => (Some(id), &[][..]),
            Self::Menu(menu) => (menu.primary(), menu.shown()),
            Self::RulerToggle(..) | Self::Divider | Self::EditText | Self::BalloonAddTail | Self::BalloonFit | Self::BalloonMargin | Self::LeaveVectorGroup => (None, &[][..]),
        };
        primary.into_iter().chain(shown.iter().copied())
    }
}

struct Plan {
    kind: CanvasBarKind,
    label: Option<CanvasBarCaption>,
    items: Vec<PlanItem>,
    completion: Vec<PlanItem>,
    placement: Option<CanvasBarPlacement>,
}

impl<R: CanvasRenderer> UiSession<R> {
    fn track_selection(&mut self) {
        let tool = self.layer_interaction.tool;
        if self.canvas_bar.tool.replace(tool).is_some_and(|previous| previous != tool) {
            self.canvas_bar.armed = false;
        }
        let history = std::mem::take(&mut self.canvas_bar.history);
        let selection = self.engine.document().working.selection.as_ref();
        let previous = self.canvas_bar.selection.as_ref().map(|s| &s.0);
        if (selection.is_none() && previous.is_none()) || selection.zip(previous).is_some_and(|(a, b)| same_selection(a, b)) {
            return;
        }
        self.canvas_bar.armed = selection.is_some() && !history;
        self.canvas_bar.selection = selection.map(|selection| {
            let bounds = (!selection.inverted)
                .then(|| selection.bounds())
                .filter(|b| !b.is_empty())
                .map(|b| [b.min.x, b.min.y, b.max.x, b.max.y]);
            (selection.clone(), bounds)
        });
    }

    fn selection_plan(&self) -> Option<Plan> {
        self.engine.document().working.selection.as_ref()?;
        let tool = self.layer_interaction.tool;
        let offered = tool.selection_tool().is_some()
            || tool == LayerCanvasTool::Move
            || (self.canvas_bar.armed && !tool.draws());
        if !offered {
            return None;
        }
        let edge = matches!(tool.selection_tool(), Some(SelectionTool::Tonal | SelectionTool::Brush))
            || self.canvas_bar.selection.as_ref().is_none_or(|s| s.1.is_none());
        Some(Plan {
            kind: CanvasBarKind::Selection,
            label: None,
            items: Vec::new(),
            completion: vec![PlanItem::Command(CommandId::Deselect)],
            placement: edge.then_some(CanvasBarPlacement::BottomEdge),
        })
    }

    fn build_selection_bar(&self) -> (Vec<SettingsBarEntry>, Vec<CanvasBarItem>, bool) {
        let (loc, doc) = (self.localization(), self.engine.document());
        let source = self.selection_masks.artwork().or(doc.working.occurrence).and_then(|id| doc.scene().occurrence(id));
        let has_opacity = source.is_some_and(|o| matches!(o.kind(), LayerKind::Paint | LayerKind::Object));
        let has_mask = source.is_some_and(|o| o.mask.is_some());
        let active_mask = doc.working.occurrence.and_then(|id| Some((id, doc.scene().occurrence(id)?.mask.is_some())));
        let saved = self.state.workspace.layout.bar_settings.get(SELECTION_BAR_KEY).map(Vec::as_slice);
        let entries: Vec<SettingsBarEntry> = settings::resolve_selection_bar_entries(saved)
            .into_iter()
            .map(|entry| {
                if is_bar_divider_id(&entry.id) {
                    return SettingsBarEntry { id: entry.id, visible: true, item: None, reset: None };
                }
                let item = settings::SELECTION_BAR_SPECS.iter().find(|s| s.id == entry.id).and_then(|spec| match spec.kind {
                    settings::SelectionRowKind::Divider => None,
                    settings::SelectionRowKind::Command { command, label, icon } => {
                        let mut state = self.published_command(command).into_owned();
                        if let Some(msg) = label { state.label = loc.text(msg); }
                        let checkable = command == CommandId::SelectionOutline;
                        let face = if checkable { CanvasBarFace::Toggle } else { CanvasBarFace::Action };
                        Some(CanvasBarItem {
                            icon: icon.or(state.icon), icon_only: true,
                            ..CanvasBarItem::plain(ToolOption::Action { state, checkable, menu: None }, "".into())
                        }.with_setting(spec.id, face, CanvasBarRow::Bottom))
                    }
                    settings::SelectionRowKind::Mask { hide } => {
                        let cmd = self.published_command(CommandId::MaskSelection);
                        let masked = active_mask.is_some_and(|(_, m)| m);
                        let msg = match (hide, masked) {
                            (false, false) => MessageId::RESOURCES_LAYER_MENU_MASK_REVEAL_SELECTION,
                            (false, true) => MessageId::RESOURCES_LAYER_MENU_REPLACE_MASK_REVEAL_SELECTION,
                            (true, false) => MessageId::RESOURCES_LAYER_MENU_MASK_HIDE_SELECTION,
                            (true, true) => MessageId::RESOURCES_LAYER_MENU_REPLACE_MASK_HIDE_SELECTION,
                        };
                        let (layer_id, enabled) = active_mask.map_or((0, false), |(id, _)| (occurrence_token(id), cmd.enabled));
                        let tool_item = ToolSetItem {
                            label: loc.text(msg), icon: if hide { "mask-hide" } else { "mask" },
                            action: UiAction::Layer { action: LayerAction::MaskSelection { id: layer_id, hide } },
                            tap_action: None, selected: false, enabled, disabled_reason: cmd.disabled_reason.clone(),
                            tooltip: None, preview: None, changed: false,
                        };
                        Some(CanvasBarItem::from_item(spec.id, tool_item, true, false).with_setting(spec.id, CanvasBarFace::Action, CanvasBarRow::Bottom))
                    }
                    settings::SelectionRowKind::Menu(menu) => {
                        if (menu == CanvasBarMenu::FromLayerOpacity && !has_opacity) || (menu == CanvasBarMenu::FromLayerMask && !has_mask) {
                            return None;
                        }
                        let mut item = self.canvas_bar_menu_item(menu);
                        item.menu_enabled = Some(menu_sections_enabled(&self.canvas_bar_menu_sections(menu)));
                        Some(item.with_setting(spec.id, CanvasBarFace::Action, CanvasBarRow::Bottom))
                    }
                });
                SettingsBarEntry { id: entry.id, visible: entry.visible, item, reset: None }
            })
            .collect();
        let (mut items, mut separated) = (Vec::new(), false);
        for entry in &entries {
            if entry.is_divider() { separated = !items.is_empty(); continue; }
            if entry.visible && let Some(item) = &entry.item {
                items.push(CanvasBarItem { separated: std::mem::take(&mut separated), ..item.clone() });
            }
        }
        (entries, items, saved.is_some())
    }

    /// Quick Mask, Selection Layer editing and layer-mask editing: a label,
    /// the mode's actions and its exit along the bottom edge.
    fn mode_plan(&self) -> Option<Plan> {
        let doc = self.engine.document();
        let command = PlanItem::Command;
        let short = self.logical_viewport.is_some_and(|[width, _]| width < CANVAS_BAR_NARROW_WIDTH);
        let (kind, label, items, exit) = match self.selection_masks.target() {
            Some(layer_core::SelectionTarget::Current) => (
                CanvasBarKind::QuickMask,
                CanvasBarCaption::Message(if short { MessageId::TOOLBAR_MASK } else { MessageId::TOOLBAR_QUICK_MASK }),
                vec![
                    command(CommandId::RefineEdge),
                    command(CommandId::InvertSelection),
                    command(CommandId::FillSelectionMask),
                    command(CommandId::ClearSelectionMask),
                    PlanItem::Menu(CanvasBarMenu::Refine),
                    command(CommandId::SaveSelectionLayer),
                ],
                PlanItem::Button(CommandId::ReturnToArtwork, MessageId::TOOLBAR_EXIT),
            ),
            Some(layer_core::SelectionTarget::Saved(id)) => (
                CanvasBarKind::SelectionLayer,
                if short { CanvasBarCaption::Name(doc.scene().occurrence(id)?.name.clone()) }
                else { CanvasBarCaption::Editing { message: MessageId::TOOLBAR_EDITING_LAYER, name: doc.scene().occurrence(id)?.name.clone() } },
                vec![command(CommandId::RefineEdge), command(CommandId::LoadSelectionLayer), command(CommandId::InvertSelectionLayer)],
                PlanItem::Button(CommandId::ReturnToArtwork, if short { MessageId::TOOLBAR_EXIT } else { MessageId::TOOLBAR_RETURN_TO_ARTWORK }),
            ),
            None if matches!(doc.working.target, Some(SourceTarget::Coverage(_))) => {
                let layer = doc.scene().occurrence(doc.working.occurrence?)?;
                layer.mask.as_ref()?;
                (
                    CanvasBarKind::LayerMask,
                    CanvasBarCaption::Editing { message: MessageId::TOOLBAR_EDITING_MASK, name: layer.name.clone() },
                    vec![command(CommandId::InvertLayerMask), command(CommandId::LayerMaskEnabled), command(CommandId::ApplyLayerMask)],
                    PlanItem::Button(CommandId::EditLayerContent, MessageId::TOOLBAR_EDIT_CONTENT),
                )
            }
            None => return None,
        };
        Some(Plan {
            kind,
            label: Some(label),
            items,
            completion: vec![exit],
            placement: Some(CanvasBarPlacement::BottomEdge),
        })
    }

    /// The Clone source disc, once tapped.
    fn clone_source_plan(&self) -> Option<Plan> {
        (self.retouch.bar && self.clone_disc().is_some()).then(|| Plan {
            kind: CanvasBarKind::CloneSource,
            label: None,
            items: self.clone_actions().into_iter().map(|a| a.command).filter(|id| !CLONE_MORE.contains(id)).map(PlanItem::Command).collect(),
            completion: Vec::new(),
            placement: None,
        })
    }

    /// A guide selected with the Ruler or Move tool.
    fn guide_plan(&self) -> Option<Plan> {
        if !self.guide_bar_tool() && !self.finger_object_kind(super::finger_input::FingerObjectKind::Ruler) { return None; }
        let ruler = self.selected_ruler()?;
        let mut items = vec![PlanItem::Command(CommandId::SnapRulers)];
        match ruler.geometry.kind() {
            RulerKind::Straight => items.extend([
                PlanItem::RulerToggle("straight-parallel", MessageId::TOOL_RULERS_PARALLEL, RulerAction::ToggleParallel, self.repeat_on(RulerKind::Straight)),
                PlanItem::Command(CommandId::StraightenToGuide),
            ]),
            RulerKind::Symmetry => items.push(PlanItem::Menu(CanvasBarMenu::Symmetry)),
            RulerKind::Perspective => items.push(PlanItem::Menu(CanvasBarMenu::Perspective)),
            RulerKind::Ellipse => items.extend([
                PlanItem::RulerToggle("ellipse-circle", MessageId::TOOLBAR_1_1, RulerAction::ToggleEllipseCircle, self.rulers.ellipse_circle),
                PlanItem::RulerToggle("ellipse-rings", MessageId::TOOL_RULER_RINGS, RulerAction::ToggleEllipseRings, self.repeat_on(RulerKind::Ellipse)),
            ]),
            RulerKind::Radial => {}
        }
        items.push(PlanItem::Command(CommandId::DeleteRuler));
        Some(Plan {
            kind: CanvasBarKind::Guide,
            label: None,
            items,
            completion: Vec::new(),
            placement: Some(CanvasBarPlacement::ToolSettings),
        })
    }

    fn vector_plan(&self) -> Option<Plan> {
        let layer = self.editing_vector_layer()?;
        if self.finger.object.is_some() && !self.finger_object_kind(super::finger_input::FingerObjectKind::Vector) { return None; }
        let tool = self.finger_object_tool();
        let placement = self.phone_layout().is_some().then_some(CanvasBarPlacement::BottomEdge);
        if tool == LayerCanvasTool::Paint {
            self.active_recent_snap()?;
            return Some(Plan {
                kind: CanvasBarKind::VectorSnap,
                label: None,
                items: vec![PlanItem::Menu(CanvasBarMenu::EditShape)],
                completion: Vec::new(),
                placement,
            });
        }
        let in_group = !self.vector_group_scope(layer).is_empty();
        let selection = self.selected_vector_items();
        if selection.is_none() && !(tool == LayerCanvasTool::Move && in_group) {
            return None;
        }
        match tool {
            LayerCanvasTool::Move => {
                let mut items = Vec::new();
                if let Some(selection) = selection {
                    if self.active_recent_snap().is_some_and(|snap| *selection.items == snap.items) {
                        items.push(PlanItem::Menu(CanvasBarMenu::EditShape));
                        items.push(PlanItem::Divider);
                    }
                    if self.selected_single_balloon().is_some() {
                        items.extend([
                            PlanItem::EditText,
                            PlanItem::BalloonAddTail,
                            PlanItem::BalloonFit,
                            PlanItem::BalloonMargin,
                            PlanItem::Command(CommandId::EditPoints),
                        ]);
                    } else if self.only_texts_selected() {
                        if self.selected_text().is_some() {
                            items.push(PlanItem::EditText);
                            let shapes: &[CommandId] = if self.selected_text_on_path() { &[CommandId::EditPoints, CommandId::FlipTextSide, CommandId::DistortText] } else { &[CommandId::BendText, CommandId::DistortText] };
                            items.extend(shapes.iter().copied().map(PlanItem::Command));
                        }
                        items.extend([
                            PlanItem::Divider,
                            PlanItem::Command(CommandId::ClearSelected),
                            PlanItem::Command(CommandId::DuplicateVectorPaths),
                        ]);
                    } else {
                        items.extend([
                            PlanItem::Command(CommandId::EditPoints),
                            PlanItem::Divider,
                            PlanItem::Command(CommandId::TransformFlipHorizontal),
                            PlanItem::Command(CommandId::ClearSelected),
                            PlanItem::Command(CommandId::DuplicateVectorPaths),
                        ]);
                    }
                }
                let label = (in_group && items.is_empty()).then_some(CanvasBarCaption::Message(MessageId::RESOURCES_LAYER_TYPE_GROUP));
                Some(Plan {
                    kind: CanvasBarKind::VectorPaths,
                    label,
                    items,
                    completion: if in_group { vec![PlanItem::LeaveVectorGroup] } else { Vec::new() },
                    placement,
                })
            }
            LayerCanvasTool::EditPoints => Some(Plan {
                kind: CanvasBarKind::VectorPoints,
                label: None,
                items: vec![
                    PlanItem::Command(CommandId::SmoothPoints),
                    PlanItem::Command(CommandId::CornerPoints),
                    PlanItem::Divider,
                    PlanItem::Command(CommandId::ClearSelected),
                ],
                completion: vec![PlanItem::Button(CommandId::Move, MessageId::COMMON_DONE)],
                placement,
            }),
            _ => None,
        }
    }

    fn object_plan(&self, completion: [CommandId; 2]) -> Option<Plan> {
        let placing = self.objects.placing();
        if self.object_target().is_none() || !matches!(self.finger_object_tool(), LayerCanvasTool::Move | LayerCanvasTool::Transform)
            || (!placing && self.engine.document().selected_objects().is_empty()) { return None; }
        let transforms = [CommandId::TransformFlipHorizontal, CommandId::PlacementOriginalSize];
        Some(Plan {
            kind: if placing { CanvasBarKind::Placement } else { CanvasBarKind::Transform },
            label: (self.engine.document().selected_objects().len() > 1).then(|| CanvasBarCaption::Layers(self.engine.document().selected_objects().len())),
            items: transforms.into_iter().map(PlanItem::Command).collect(),
            completion: if placing { completion.map(PlanItem::Command).into() } else { Vec::new() },
            placement: None,
        })
    }

    fn canvas_bar_plan(&self) -> Option<Plan> {
        if let Some((message, name)) = self.match_caption() {
            let label = match name {
                Some(name) => CanvasBarCaption::Editing { message, name },
                None => CanvasBarCaption::Message(message),
            };
            return Some(Plan {
                kind: CanvasBarKind::Picker,
                label: Some(label),
                items: Vec::new(),
                completion: vec![
                    PlanItem::Button(CommandId::CancelTransform, MessageId::TOOLBAR_CANCEL),
                    PlanItem::Button(CommandId::ApplyTransform, MessageId::COMMON_DONE),
                ],
                placement: Some(CanvasBarPlacement::BottomEdge),
            });
        }
        if self.typing.open() || self.trying_item() { return None; }
        if let Some(message) = self
            .perspective_prompt_caption()
            .or_else(|| self.choosing_text_path().then_some(MessageId::TEXT_CHOOSE_PATH))
            .or_else(|| self.balloon_pick_caption())
        {
            return Some(Plan {
                kind: CanvasBarKind::Picker,
                label: Some(CanvasBarCaption::Message(message)),
                items: Vec::new(),
                completion: vec![PlanItem::Button(CommandId::CancelTransform, MessageId::TOOLBAR_CANCEL)],
                placement: Some(CanvasBarPlacement::BottomEdge),
            });
        }
        if self.targeted_curve.is_some() {
            return Some(Plan {kind:CanvasBarKind::Picker,label:Some(CanvasBarCaption::Message(MessageId::RESOURCES_CURVE_TARGETED_PROMPT)),
                items:Vec::new(),completion:vec![PlanItem::Button(CommandId::Eyedropper,MessageId::COMMON_DONE)],placement:Some(CanvasBarPlacement::BottomEdge)});
        }
        if let Some(calibration)=&self.eyedropper.calibration {
            let prompt=match calibration.role {layer_core::levels::CalibrationRole::Black=>MessageId::RESOURCES_PICKER_BLACK_PROMPT,layer_core::levels::CalibrationRole::White=>MessageId::RESOURCES_PICKER_WHITE_PROMPT,_=>MessageId::RESOURCES_PICKER_PROMPT};
            return Some(Plan { kind: CanvasBarKind::Picker, label: Some(CanvasBarCaption::Message(prompt)),
                items: Vec::new(), completion: vec![PlanItem::Button(CommandId::Eyedropper, MessageId::TOOLBAR_CANCEL)],
                placement: Some(CanvasBarPlacement::BottomEdge) });
        }
        if self.filter_trial.is_some() { return None; }
        if self.content_bounds.baking() {
            return Some(Plan { kind: CanvasBarKind::Transform, label: Some(CanvasBarCaption::Message(MessageId::TRANSFORM_APPLYING)),
                items: Vec::new(), completion: vec![PlanItem::Command(CommandId::CancelTransform)],
                placement: Some(CanvasBarPlacement::BottomEdge) });
        }
        let completion = [CommandId::CancelTransform, CommandId::ApplyTransform];
        if self.cropping() {
            return Some(Plan {
                kind: CanvasBarKind::Crop,
                label: None,
                items: ToolActionGroup::CropRatio
                    .commands()
                    .iter()
                    .chain(&[CommandId::CropSwapOrientation, CommandId::CropFitContent, CommandId::CropStraighten])
                    .map(|&id| PlanItem::Command(id))
                    .collect(),
                completion: completion.map(PlanItem::Command).into(),
                placement: Some(CanvasBarPlacement::BottomEdge),
            });
        }
        if let Some(edge) = &self.operation.edge {
            let narrow = self.canvas_bar_narrow(CanvasBarKind::RefineEdge);
            let outcome = match (edge.fringe, narrow) {
                (false, _) => MessageId::COMMON_APPLY,
                (true, true) => MessageId::TOOLBAR_MASKED_COPY,
                (true, false) => MessageId::COMMAND_MAKE_MASKED_COPY,
            };
            return Some(Plan {
                kind: CanvasBarKind::RefineEdge,
                label: None,
                items: ToolActionGroup::EdgeStroke.commands().iter().map(|&id| PlanItem::Command(id))
                    .chain((!narrow).then_some(PlanItem::Divider))
                    .chain([PlanItem::Menu(CanvasBarMenu::EdgeView), PlanItem::Command(CommandId::EdgeRemoveFringe)]).collect(),
                completion: vec![
                    if narrow { PlanItem::Command(CommandId::CancelTransform) } else { PlanItem::Button(CommandId::CancelTransform, MessageId::TOOLBAR_CANCEL) },
                    PlanItem::Button(CommandId::ApplyTransform, outcome),
                ],
                placement: Some(CanvasBarPlacement::BottomEdge),
            });
        }
        if let Some(plan) = self.object_plan(completion) {
            return Some(plan);
        }
        if !self.operation.active() && self.vector_paths.drafting() {
            return Some(Plan {
                kind: CanvasBarKind::Polygon,
                label: None,
                items: vec![PlanItem::Command(CommandId::RemoveSelectionPoint)],
                completion: [CommandId::CancelPath, CommandId::FinishPath].map(PlanItem::Command).into(),
                placement: Some(CanvasBarPlacement::BottomEdge),
            });
        }
        if !self.operation.active() {
            let polygon = self.layer_interaction.tool
                == (LayerCanvasTool::Selection { kind: SelectionTool::Polygon })
                && !self.layer_interaction.path.is_empty();
            if !polygon {
                return self
                    .vector_plan()
                    .or_else(|| self.clone_source_plan())
                    .or_else(|| self.guide_plan())
                    .or_else(|| self.mode_plan())
                    .or_else(|| self.selection_plan());
            }
            return Some(Plan {
                kind: CanvasBarKind::Polygon,
                label: None,
                items: vec![PlanItem::Command(CommandId::RemoveSelectionPoint)],
                completion: [CommandId::CancelSelection, CommandId::CompleteSelection].map(PlanItem::Command).into(),
                placement: Some(CanvasBarPlacement::BottomEdge),
            });
        }
        let count = self.operation.placement_count();
        let label = if self.operation.outline() {
            Some(CanvasBarCaption::Message(MessageId::TOOLBAR_TRANSFORM_OUTLINE))
        } else {
            (count > 1).then_some(CanvasBarCaption::Layers(count))
        };
        let offered = |id: &CommandId| self.state.tool_actions.iter().any(|a| a.command == *id);
        let modes = [
            CommandId::TransformFree,
            CommandId::TransformDistort,
            CommandId::TransformWarp,
            CommandId::TransformUniform,
            CommandId::TransformPerspective,
        ];
        let warp = self.warp_cells().map(|_| [PlanItem::Menu(CanvasBarMenu::WarpGrid), PlanItem::Command(CommandId::WarpSelectPoints)]);
        let turns = [CommandId::TransformFlipHorizontal, CommandId::TransformSnapping];
        Some(Plan {
            kind: if self.operation.placing() { CanvasBarKind::Placement } else { CanvasBarKind::Transform },
            label,
            items: modes.iter().filter(|id| offered(id)).map(|&id| PlanItem::Command(id))
                .chain(warp.into_iter().flatten())
                .chain([PlanItem::Divider])
                .chain(turns.iter().filter(|id| offered(id)).map(|&id| PlanItem::Command(id)))
                .collect(),
            completion: completion.map(PlanItem::Command).into(),
            placement: None,
        })
    }

    pub(crate) fn canvas_bar_more_raw_sections(&self, context: CanvasBarContext) -> Vec<Vec<ContextMenuItem>> {
        let kind = context.kind;
        let offered = |id: &CommandId| self.state.tool_actions.iter().any(|a| a.command == *id);
        let item = |&id: &CommandId| self.bar_command_item(id);
        match kind {
            CanvasBarKind::Transform | CanvasBarKind::Placement if self.operation.active() => {
                let interpolation: Vec<_> = ToolActionGroup::TransformInterpolation.commands().iter().filter(|id| offered(id)).map(item).collect();
                vec![
                    TURNS.iter().filter(|id| offered(id)).map(item).collect(),
                    self.bar_submenu(ToolActionGroup::TransformInterpolation, interpolation),
                ]
            }
            CanvasBarKind::Transform | CanvasBarKind::Placement if self.object_target().is_some() => vec![
                TURNS.iter().map(item).collect(),
                self.bar_submenu(ToolActionGroup::TransformInterpolation, [CommandId::TransformNearest, CommandId::TransformBilinear].iter().map(item).collect()),
            ],
            CanvasBarKind::Crop => vec![
                self.bar_submenu(ToolActionGroup::CropOverlay, ToolActionGroup::CropOverlay.commands().iter().map(item).collect()),
                [CommandId::CropDeleteCroppedPixels, CommandId::ResetTransform].iter().map(item).collect(),
            ],
            CanvasBarKind::RefineEdge => vec![vec![item(&CommandId::ResetTransform)]],
            CanvasBarKind::Guide => {
                let centered = self.selected_ruler().is_some_and(|r| r.geometry.center().is_some());
                let ruler_tool = matches!(self.layer_interaction.tool, LayerCanvasTool::Ruler { .. });
                let station = ruler_tool.then(|| {
                    self.selected_ruler()
                        .and_then(|r| r.geometry.perspective())
                        .filter(|p| !p.is_isometric())
                        .map(|p| ContextMenuItem {
                            enabled: p.can_change_lens(),
                            selected: Some(self.rulers.station_point),
                            ..ContextMenuItem::command(
                                self.localization().text(MessageId::TOOL_PERSPECTIVE_STATION_POINT).as_ref(),
                                UiAction::Ruler { action: RulerAction::ToggleStationPoint },
                            )
                        })
                }).flatten();
                let mut sections = vec![
                    [CommandId::PauseRuler]
                        .iter()
                        .chain(centered.then_some(&CommandId::CenterRuler))
                        .chain([&CommandId::ShowRulers])
                        .map(item)
                        .chain(station)
                        .collect(),
                ];
                let submenu = |option| match option {
                    ToolOption::Choice { label, items, .. } => Some(ContextMenuItem::submenu(&label, vec![choice_items(&items, true, &Some)])),
                    ToolOption::Checklist { label, items, .. } => Some(ContextMenuItem::submenu(&label, vec![choice_items(&items, false, &Some)])),
                    _ => None,
                };
                if self.fixed_settings_presented() && self.finger_object_tool() == LayerCanvasTool::Move {
                    let snapping = ContextMenuItem { label: self.localization().text(MessageId::TOOLBAR_SNAP_OBJECTS).to_string(), ..item(&CommandId::TransformSnapping) };
                    sections.push(vec![item(&CommandId::MoveLeaveCopy), snapping, item(&CommandId::ObjectAllLayers)]);
                }
                if self.fixed_settings_presented() {
                    let perspective: Vec<_> = [self.perspective_directions(), ruler_tool.then(|| self.perspective_edge_sets()).flatten()].into_iter().flatten().filter_map(submenu).collect();
                    if !perspective.is_empty() { sections.push(perspective); }
                }
                let more = ruler_tool.then(|| self.selected_ruler().and_then(|r| match r.geometry.kind() {
                    RulerKind::Symmetry => Some(item(&CommandId::NewSymmetryRuler)),
                    RulerKind::Perspective => Some(item(&CommandId::NewPerspectiveRuler)),
                    _ => None,
                })).flatten();
                let mut picked_items = Vec::new();
                if ruler_tool && let Some(p) = self.selected_ruler().and_then(|r| r.geometry.perspective()) {
                    let cmd = |id, action| ContextMenuItem::command(self.localization().text(id).as_ref(), UiAction::Ruler { action });
                    if let Some(slot) = self.selected_perspective_point(p) {
                        if p.can_delete_point(slot) { picked_items.push(cmd(MessageId::TOOL_PERSPECTIVE_DELETE_POINT, RulerAction::DeletePerspectivePoint { slot: slot as u8 })); }
                        if p.has_point(slot) {
                            picked_items.push(ContextMenuItem { selected: Some(p.locked.contains(slot)), ..cmd(MessageId::TOOL_PERSPECTIVE_LOCK_POINT, RulerAction::ToggleLockPoint { slot: slot as u8 }) });
                            picked_items.push(ContextMenuItem { enabled: p.line_count() < layer_core::MAX_PERSPECTIVE_LINES, ..cmd(MessageId::TOOL_PERSPECTIVE_ADD_LINE, RulerAction::StartAddLine { slot: slot as u8 }) });
                        }
                    } else if let Some(index) = self.selected_perspective_line(p) {
                        picked_items.push(cmd(MessageId::TOOL_PERSPECTIVE_DELETE_LINE, RulerAction::DeletePerspectiveLine { index: index as u8 }));
                    }
                }
                let rest: Vec<_> = [self.guide_layers(), self.saved_guides()].into_iter().flatten().filter_map(submenu).chain(more).collect();
                if !rest.is_empty() { sections.push(rest); }
                if !picked_items.is_empty() { sections.push(picked_items); }
                sections
            }
            CanvasBarKind::CloneSource => {
                vec![self.clone_actions().iter().map(|a| a.command).filter(|id| CLONE_MORE.contains(id)).map(|id| self.bar_command_item(id)).collect()]
            }
            CanvasBarKind::VectorPaths => {
                if self.selected_vector_items().is_none() {
                    return Vec::new();
                }
                let arrange = [CommandId::BringToFront, CommandId::BringForward, CommandId::SendBackward, CommandId::SendToBack]
                    .iter().map(item).collect();
                let mut sections = vec![
                    TURNS.iter().map(item).collect(),
                    vec![
                        ContextMenuItem::submenu(self.localization().text(MessageId::MENU_ARRANGE).as_ref(), vec![arrange]),
                        self.align_submenu(false),
                    ],
                    [CommandId::GroupObjects, CommandId::UngroupObjects].iter().map(item).collect(),
                ];
                let mut balloon_items = Vec::new();
                if let Some((flow, link, sep, crop, remove_crop)) = self.balloon_more_state() {
                    let loc = self.localization();
                    let b_item = |label, action, enabled| ContextMenuItem {
                        enabled,
                        ..ContextMenuItem::command(loc.text(label).as_ref(), UiAction::Balloon { action })
                    };
                    if self.selected_single_balloon().is_some() {
                        balloon_items.push(b_item(MessageId::BALLOON_REMOVE_TAIL, super::text_balloon::BalloonAction::RemoveTail, self.balloon_remove_tail_enabled()));
                    }
                    if flow {
                        balloon_items.push(b_item(MessageId::BALLOON_FLOW_AROUND, super::text_balloon::BalloonAction::FlowAround, self.vector_paths_editable()));
                    }
                    if link {
                        balloon_items.push(b_item(MessageId::BALLOON_LINK_BALLOONS, super::text_balloon::BalloonAction::LinkBalloons, self.vector_paths_editable()));
                    }
                    if sep {
                        balloon_items.push(b_item(MessageId::BALLOON_SEPARATE_BALLOONS, super::text_balloon::BalloonAction::SeparateBalloons, self.vector_paths_editable()));
                    }
                    if crop {
                        balloon_items.push(b_item(MessageId::BALLOON_CROP_AT_PANEL, super::text_balloon::BalloonAction::CropAtPanel, self.vector_paths_editable()));
                    }
                    if remove_crop {
                        balloon_items.push(b_item(MessageId::BALLOON_REMOVE_PANEL_CROP, super::text_balloon::BalloonAction::RemovePanelCrop, self.vector_paths_editable()));
                    }
                }
                if self.selected_plain_closed_path().is_some() {
                    let loc = self.localization();
                    balloon_items.insert(0, ContextMenuItem {
                        enabled: self.balloon_make_balloon_enabled(),
                        ..ContextMenuItem::command(loc.text(MessageId::BALLOON_MAKE_BALLOON).as_ref(), UiAction::Balloon { action: super::text_balloon::BalloonAction::MakeBalloon })
                    });
                }
                if !balloon_items.is_empty() {
                    sections.insert(0, balloon_items);
                }
                if self.selected_single_balloon().is_some() {
                    sections.insert(1, [CommandId::ClearSelected, CommandId::DuplicateVectorPaths].iter().map(item).collect());
                }
                if self.selected_text().is_some() {
                    sections.insert(0, [CommandId::TextOnPath].iter().map(item).collect());
                    sections.insert(1, CONVERSIONS.iter().filter(|id| self.text_convert_refusal(**id).is_ok()).map(item).collect());
                }
                if !self.only_texts_selected() {
                    sections.extend([
                        [CommandId::JoinPaths, CommandId::ClosePath, CommandId::ReversePath].iter().map(item).collect(),
                        [CommandId::MakeCompoundPath, CommandId::ReleaseCompoundPath].iter().map(item).collect(),
                        [CommandId::SimplifyPaths, CommandId::TextOnPath].iter().map(item).collect(),
                    ]);
                }
                if self.fixed_settings_presented() {
                    sections.push(
                        [CommandId::MoveLeaveCopy, CommandId::TransformSnapping, CommandId::ObjectAllLayers]
                            .iter()
                            .chain((!self.only_texts_selected()).then_some(&CommandId::ScaleOutlineWidths))
                            .map(item)
                            .collect(),
                    );
                }
                sections
            }
            CanvasBarKind::VectorPoints => vec![
                [CommandId::SplitPath, CommandId::JoinPaths, CommandId::ClosePath, CommandId::ReversePath].iter().map(item).collect(),
                vec![item(&CommandId::SimplifyPaths)],
            ],
            _ => Vec::new(),
        }
    }

    pub(crate) fn canvas_bar_more_context_sections(&self, kind: CanvasBarKind) -> Vec<Vec<ContextMenuItem>> {
        match kind {
            CanvasBarKind::QuickMask | CanvasBarKind::SelectionLayer | CanvasBarKind::LayerMask => {
                self.application_menu(ApplicationMenu::Layer).sections
            }
            _ => Vec::new(),
        }
    }

    fn canvas_bar_editor_group_items(&self, context: CanvasBarContext) -> Vec<ContextMenuItem> {
        if !self.fixed_settings_presented() {
            return Vec::new();
        }
        let offers = self.controls.offers(ControlSurface::CanvasBar);
        CanvasBarEditorGroup::for_bar_kind(context.kind)
            .iter()
            .copied()
            .filter(|g| g.offered_in(&self.state))
            .filter_map(|group| {
                let source = offers.and_then(|o| o.open_bar_editor_ref(context, group))?;
                let label = group.title(
                    self.state.tool_settings.iter().filter(|s| group.setting_ids().contains(&s.id)).map(|s| s.label.as_ref()),
                    self.localization(),
                );
                Some(ContextMenuItem::command(
                    label.as_ref(),
                    ControlInput::open_editor(source),
                ))
            })
            .collect()
    }

    fn bar_submenu(&self, group: ToolActionGroup, items: Vec<ContextMenuItem>) -> Vec<ContextMenuItem> {
        (!items.is_empty()).then(|| ContextMenuItem::submenu(&group.localized_label(self.localization()), vec![items])).into_iter().collect()
    }

    fn bar_command_item(&self, id: CommandId) -> ContextMenuItem {
        let state = self.published_command(id);
        ContextMenuItem {
            enabled: state.enabled,
            selected: state.checkable.then_some(state.selected),
            ..ContextMenuItem::command(state.label.as_ref(), UiAction::Invoke { command: id })
        }
    }

    fn mask_menu_sections(&self) -> Vec<Vec<ContextMenuItem>> {
        let doc = self.engine.document();
        let l = self.localization();
        let enabled = self.published_command(CommandId::MaskSelection).enabled;
        let masks = doc.working.occurrence.and_then(|id| Some((id, doc.scene().occurrence(id)?.mask.is_some()))).map(|(id, masked)| {
            [
                (false, if masked { MessageId::RESOURCES_LAYER_MENU_REPLACE_MASK_REVEAL_SELECTION } else { MessageId::RESOURCES_LAYER_MENU_MASK_REVEAL_SELECTION }),
                (true, if masked { MessageId::RESOURCES_LAYER_MENU_REPLACE_MASK_HIDE_SELECTION } else { MessageId::RESOURCES_LAYER_MENU_MASK_HIDE_SELECTION }),
            ]
            .map(|(hide, label)| ContextMenuItem {
                enabled,
                ..ContextMenuItem::command(l.text(label).as_ref(), UiAction::Layer { action: LayerAction::MaskSelection { id: occurrence_token(id), hide } })
            })
            .to_vec()
        });
        let saved = self.saved_selection_menu_items();
        let replace = self.replace_selection_menu_items();
        vec![
            masks.unwrap_or_default(),
            vec![ContextMenuItem { selected: None, ..self.bar_command_item(CommandId::QuickMask) }],
            std::iter::once(self.bar_command_item(CommandId::SaveSelectionLayer))
                .chain((!saved.is_empty()).then(|| ContextMenuItem::submenu(l.text(MessageId::MENU_LOAD_SELECTION).as_ref(), vec![saved])))
                .chain((!replace.is_empty()).then(|| {
                    ContextMenuItem::submenu(l.text(MessageId::MENU_REPLACE_SELECTION_LAYER_FROM_CURRENT_SELECTION).as_ref(), vec![replace])
                }))
                .collect(),
        ]
        .into_iter()
        .filter(|section| !section.is_empty())
        .collect()
    }

    fn canvas_bar_anchor(&self, kind: CanvasBarKind) -> Option<[f32; 4]> {
        match kind {
            CanvasBarKind::Placement | CanvasBarKind::Transform => self.transform_document_bounds().or_else(|| self.object_frame_bounds()),
            CanvasBarKind::Polygon
            | CanvasBarKind::Picker
            | CanvasBarKind::QuickMask
            | CanvasBarKind::SelectionLayer
            | CanvasBarKind::LayerMask
            | CanvasBarKind::Crop
            | CanvasBarKind::RefineEdge
            | CanvasBarKind::Guide
            | CanvasBarKind::Settings => None,
            CanvasBarKind::Selection => self.canvas_bar.selection.as_ref().and_then(|s| s.1),
            CanvasBarKind::CloneSource => self.clone_disc_bounds(),
            CanvasBarKind::VectorPaths | CanvasBarKind::VectorPoints => self.selected_vector_bounds().or_else(|| self.vector_group_scope_bounds()),
            CanvasBarKind::VectorSnap => self.recent_snap_bounds(),
        }
    }

    pub(super) fn canvas_bar_contact(&self) -> bool {
        self.interaction.pointer.is_some() || self.touch.is_active() || self.vector_moves.gesturing() || self.balloons.dragging() || self.vector_points.gesturing() || self.vector_correct.gesturing() || self.vector_lines.active()
    }

    /// Escape dismisses what the bar edits: a selected object, guide or Clone
    /// source, Quick Mask, a Selection Layer or a layer mask.
    pub(super) fn escape_canvas_bar(&mut self, modifiers: Modifiers) -> Result<Option<UiChange>, String> {
        if self.state.settings_open || self.state.customization.is_open() || self.state.customization.header_editing {
            return Ok(None);
        }
        let trial = self.discard_item_trial();
        if trial != 0 {
            return Ok(Some(self.changed(trial, true)));
        }
        if self.finger.object.is_some() && !self.typing.open() {
            return self.release_finger_object(true).map(Some);
        }
        if self.clear_object_selection()? {
            return Ok(Some(self.changed(regions::DOCUMENT | regions::COMMANDS, true)));
        }
        if self.state.canvas_bar.as_ref().is_some_and(|bar| bar.context.kind == CanvasBarKind::VectorSnap)
            && self.clear_recent_snap()
        {
            self.refresh_commands();
            return Ok(Some(self.changed(regions::COMMANDS | regions::CANVAS_BAR, true)));
        }
        if self.clone_source_plan().is_some() {
            self.retouch.bar = false;
            self.refresh_commands();
            return Ok(Some(self.changed(regions::COMMANDS, true)));
        }
        if self.guide_plan().is_some() {
            self.rulers.selected = None;
            self.refresh_tools();
            self.layer_interaction.changed = true;
            return Ok(Some(self.changed(regions::DOCUMENT | regions::COMMANDS, true)));
        }
        let command = if self.selection_masks.target().is_some() { CommandId::ReturnToArtwork } else { CommandId::EditLayerContent };
        if !self.command_flags(command).0
            || self.held_shortcut_matches("escape", modifiers, true).iter().any(|b| self.binding_enabled(&b.action))
        {
            return Ok(None);
        }
        self.dispatch(UiAction::Invoke { command }).map(Some)
    }

    fn clear_phone_bar_sheet(&mut self, slot: CanvasBarSlot) -> u32 {
        if self.state.phone.sheet == Some(crate::PhoneSheetKind::Bar { slot }) {
            self.state.phone.sheet = None;
            regions::LAYOUT | regions::CUSTOMIZATION
        } else { 0 }
    }

    fn command_bar_owns_editor(&self, kind: CanvasBarKind) -> bool {
        self.fixed_settings_presented()
            && !CanvasBarEditorGroup::for_bar_kind(kind).is_empty()
    }

    pub(super) fn update_canvas_bar(&mut self, narrow: Option<(CanvasBarKind, bool)>) -> bool {
        if self.canvas_bar_contact() || self.operation.dragging() || self.quiet_preview_active() {
            return false;
        }
        self.track_selection();
        let visible = self.state.workspace.layout.canvas_bar;
        let Some(mut plan) = self
            .canvas_bar_plan()
            .filter(|plan| visible || plan.kind.essential())
            .filter(|plan| !plan.items.is_empty() || !plan.completion.is_empty())
        else {
            if self.canvas_bar.key.take().is_some_and(|prev| self.command_bar_owns_editor(prev.kind)) {
                let _ = self.cancel_held_tool_contacts();
            }
            let removed = self.state.canvas_bar.take().is_some();
            if removed {
                let _ = self.clear_phone_bar_sheet(CanvasBarSlot::Command);
                let _ = self.invalidate_controls(control_offers::SurfaceMask::CANVAS_BAR);
                self.sync_phone_bound_sliders();
            }
            return removed;
        };
        if !visible {
            plan.items.clear();
        }
        let selection_bar = (plan.kind == CanvasBarKind::Selection && visible).then(|| self.build_selection_bar());
        let key = CanvasBarKey {
            sample_width: self.eyedropper.calibration.as_ref().map(|calibration| calibration.width),
            language: self.localization().language(),
            visible,
            kind: plan.kind,
            toolbar: ToolbarContext { generation: 0, ..self.state.toolbar_context() },
            transaction: if self.operation.active() { self.operation.serial() } else { 0 },
            guide: self.selected_ruler().map(|r| r.id).filter(|_| plan.kind == CanvasBarKind::Guide),
            symmetry: self.selected_ruler().and_then(|r| r.geometry.symmetry()).map(|guide| (guide.mode, guide.sections)),
            perspective: self.selected_ruler().and_then(|r| r.geometry.perspective()).map(|guide| guide.active_preset()),
            perspective_pick: self.selected_ruler().and_then(|r| r.geometry.perspective()).map(|p| {
                PerspectivePick {
                    point: self.selected_perspective_point(p),
                    line: self.selected_perspective_line(p),
                    locked: p.locked,
                    lines: p.line_count(),
                    room: p.next_extra_slot().is_some(),
                    fisheye: p.fisheye_active(),
                }
            }),
            ellipse_flags: match self.selected_ruler().filter(|_| plan.kind == CanvasBarKind::Guide) {
                Some(r) if r.geometry.kind() == RulerKind::Ellipse => [self.rulers.ellipse_circle, self.repeat_on(RulerKind::Ellipse)],
                Some(r) if r.geometry.kind() == RulerKind::Straight => [false, self.repeat_on(RulerKind::Straight)],
                _ => [false; 2],
            },
            snap_choice: self.active_recent_snap().map(|snap| (snap.revision, snap.set.chosen)),
            label: plan.label.clone(),
            narrow: narrow.filter(|(kind, _)| *kind == plan.kind).map_or_else(|| self.canvas_bar_narrow(plan.kind), |(_, value)| value),
            anchor: self.canvas_bar_anchor(plan.kind),
            flags: plan
                .items
                .iter()
                .chain(&plan.completion)
                .flat_map(|item| item.commands())
                .filter_map(|id| self.state.commands.iter().find(|c| c.id == id))
                .map(|c| (c.id, c.enabled, c.selected, c.disabled_reason.clone()))
                .collect(),
            edits_text: plan.items.contains(&PlanItem::EditText).then(|| self.vector_paths_editable()),
            balloon: self.selected_balloon_bar_values().map(|(fit, m, em, sep, clip)| (fit, m.round().max(0.0) as u32, em.round().max(0.0) as u32, sep, clip)),
            in_vector_group: plan.completion.contains(&PlanItem::LeaveVectorGroup),
            selection_bar: selection_bar.clone(),
        };
        if self.canvas_bar.key.as_ref() == Some(&key) {
            return false;
        }
        let previous = self.canvas_bar.key.replace(key.clone());
        if previous.as_ref().is_none_or(|p| {
            p.kind != key.kind || p.toolbar != key.toolbar || p.transaction != key.transaction || p.guide != key.guide || p.narrow != key.narrow
        }) {
            if previous.as_ref().is_some_and(|p| p.kind != key.kind) { let _ = self.clear_phone_bar_sheet(CanvasBarSlot::Command); }
            if previous.as_ref().is_some_and(|prev| self.command_bar_owns_editor(prev.kind)) {
                let _ = self.cancel_held_tool_contacts();
            }
            self.canvas_bar.command.generation += 1;
            let _ = self.invalidate_controls(control_offers::SurfaceMask::CANVAS_BAR);
        } else if previous.as_ref().is_some_and(|p| p.selection_bar.as_ref().map(|(_, items, _)| items) != key.selection_bar.as_ref().map(|(_, items, _)| items)) {
            self.canvas_bar.command.geometry = None;
        }
        let (bar_key, mut items, entries, resettable) = match selection_bar {
            Some((entries, items, resettable)) => (Some(SELECTION_BAR_KEY.into()), items, entries, resettable),
            None => (None, Vec::new(), Vec::new(), false),
        };
        if visible {
            let shown: &[&str] = if plan.kind == CanvasBarKind::Picker { &["sample-size"] } else { &[] };
            for mut option in self.state.tool_options().into_iter().filter(|option| matches!(option, ToolOption::Choice { id, .. } if shown.contains(id))) {
                let ToolOption::Choice { label, segmented, .. } = &mut option else { continue };
                *segmented &= plan.kind == CanvasBarKind::Picker;
                let label = label.clone();
                items.push(CanvasBarItem::plain(option, label));
            }
        }
        let mut separated = false;
        for &entry in &plan.items {
            let id = match entry {
                PlanItem::Divider => {
                    separated = !items.is_empty();
                    continue;
                }
                PlanItem::Command(id) => id,
                PlanItem::Menu(_) | PlanItem::Button(..) | PlanItem::RulerToggle(..) | PlanItem::EditText | PlanItem::BalloonAddTail | PlanItem::BalloonFit | PlanItem::BalloonMargin | PlanItem::LeaveVectorGroup => {
                    items.push(CanvasBarItem { separated: std::mem::take(&mut separated), ..self.canvas_bar_item(entry) });
                    continue;
                }
            };
            let state = self.published_command(id).into_owned();
            let group = ToolSettingAction::new(id, state.checkable).group();
            match (group, items.last_mut().map(|item| &mut item.option)) {
                (Some(group), Some(ToolOption::Choice { id: current, items, .. })) if *current == group.id() => {
                    items.push(state.choice_item(self.bar_label(id)));
                }
                (Some(group), _) => items.push(CanvasBarItem {
                    separated: std::mem::take(&mut separated),
                    icon_only: key.narrow && group == ToolActionGroup::EdgeStroke,
                    ..CanvasBarItem::plain(
                        ToolOption::Choice {
                            id: group.id(),
                            label: group.localized_label(self.localization()),
                            segmented: group.segmented() && !key.narrow,
                            labeled: false,
                            columns: None,
                            beside: None,
                            before: None, heading: None, reset: None,
                            items: vec![state.choice_item(self.bar_label(id))],
                        },
                        group.localized_label(self.localization()),
                    )
                }),
                (None, _) => items.push(CanvasBarItem { separated: std::mem::take(&mut separated), ..self.canvas_bar_item(entry) }),
            }
        }
        let mut completion: Vec<CanvasBarItem> = plan.completion.iter().map(|&item| self.canvas_bar_item(item)).collect();
        if let Some(first) = completion.first_mut() {
            first.separated = (!items.is_empty() || bar_key.is_some()) && first.icon_only;
        }
        self.state.canvas_bar = Some(CanvasBarView {
            context: CanvasBarContext {
                generation: self.canvas_bar.command.generation,
                kind: plan.kind,
            },
            key: bar_key,
            mode: BarMode::Standard,
            label: plan.label.as_ref().map(|caption| caption.resolve(self.localization())),
            items,
            entries,
            completion,
            resettable,
            placement: plan.placement.unwrap_or(if visible {
                CanvasBarPlacement::NearObject
            } else {
                CanvasBarPlacement::BottomEdge
            }),
            anchor: key.anchor,
        });
        self.sync_bar_offers(CanvasBarSlot::Command);
        self.sync_phone_bound_sliders();
        true
    }

    fn settings_bar_source(&self) -> Option<settings::SettingsBarSource> {
        if let Some(trial) = self.filter_settings_bar().or_else(|| self.simplify_settings_bar()).or_else(|| self.text_shape_settings_bar()) {
            return Some(trial);
        }
        let typing = self.typing.open();
        if self.fonts_replace_keyboard() { return None; }
        if !typing && !self.tool_settings_bar_shown() {
            return None;
        }
        let phone = self.phone_layout().is_some();
        if (typing || self.state.workspace.layout.fixed_settings() || phone)
            && let Some((key, mut entries)) = self.state.settings_bar_items()
        {
            if typing && key == "text" {
                self.bind_typing_properties(&mut entries, phone);
            }
            for entry in &mut entries {
                if let Some(item) = entry.item.as_mut() && item.reset_plan.is_none() {
                    item.reset_plan = self.option_reset_plan(&item.option);
                }
            }
            let label = self.state.settings_bar_title(key);
            if phone && key == "select/brush" && self.snap_selection_active()
                && let Some(entry) = entries.iter_mut().find(|e| e.id == "selection_brush_hardness")
            {
                entry.item = None;
                entry.reset = None;
            }
            let mut items: Vec<_> = entries
                .iter()
                .filter(|e| e.visible)
                .filter_map(|e| e.item.clone())
                .collect();
            if key == "vector_eraser" && self.has_brush_guides() {
                items.push(self.brush_guides_bar_item());
            }
            return Some(settings::SettingsBarSource {
                key: Some(key.into()),
                mode: if typing { BarMode::KeepClear } else { BarMode::Standard },
                label,
                items,
                entries,
                completion: if typing { settings::text_completion(self.localization()) } else { Vec::new() },
                resettable: self.state.workspace.layout.bar_settings.contains_key(key),
            });
        }
        self.brush_settings_bar()
    }

    pub(super) fn settings_bar_misses_trial(&self) -> bool {
        let filter = self.canvas_bar.settings_key.as_ref().and_then(|shown| shown.trial.as_ref()).map(|trial| trial.serial);
        let bar = self.state.settings_bar.as_ref();
        filter != self.active_filter_trial_serial()
            || bar.is_some_and(|bar| filter.is_none() && bar.mode.is_trial()) != self.trying_item()
            || bar.is_some_and(|bar| bar.mode.is_keep_clear()) != (self.typing.open() && !self.fonts_replace_keyboard())
    }

    pub(super) fn retire_settings_bar(&mut self) -> u32 {
        self.canvas_bar.settings_key = None;
        if self.state.settings_bar.take().is_none() { return 0; }
        let mut retired = regions::SETTINGS_BAR | self.clear_phone_bar_sheet(CanvasBarSlot::Settings);
        retired |= self.invalidate_controls(control_offers::SurfaceMask::SETTINGS_BAR);
        self.sync_phone_bound_sliders();
        retired
    }

    pub(super) fn update_settings_bar(&mut self) -> u32 {
        let handle_drag = self.trial_handle_dragging();
        if !self.settings_bar_misses_trial() && ((!handle_drag && (self.canvas_bar_contact() || self.quiet_preview_active())) || self.operation.dragging()) {
            return 0;
        }
        let zen = if self.phone_layout().is_some() {
            self.state.phone.hidden
        } else {
            self.state.workspace.zen_mode
        };
        let suppressed = (zen && !self.trying_item() && !self.typing.open())
            || self.operation.active()
            || self.cropping()
            || self.content_bounds.baking()
            || self.targeted_curve.is_some()
            || self.rulers.matching.is_some()
            || self.rulers.prompt.is_some()
            || self.choosing_text_path()
            || self.choosing_balloon_target()
            || self.eyedropper.calibration.is_some()
            || self.state.canvas_bar.as_ref().is_some_and(|bar| matches!(bar.context.kind, CanvasBarKind::Guide | CanvasBarKind::VectorPaths));
        let language = self.localization().language();
        let toolbar = ToolbarContext { generation: 0, ..self.state.toolbar_context() };
        if !suppressed
            && let Some(trial) = self.filter_trial.as_ref()
            && let Some(prev) = self.canvas_bar.settings_key.as_ref()
            && prev.language == language
            && prev.toolbar == toolbar
            && prev.trial.as_ref().is_some_and(|t| t.matches_structure(self))
            && self.state.settings_bar.is_some()
        {
            let rev = trial.candidate.revision;
            if prev.trial.as_ref().is_some_and(|t| t.candidate_revision == rev) {
                return 0;
            }
            if let Some(bar) = self.state.settings_bar.as_mut()
                && settings::patch_filter_bar_values(bar, &trial.properties.controls)
            {
                if let Some(key) = self.canvas_bar.settings_key.as_mut().and_then(|k| k.trial.as_mut()) {
                    key.candidate_revision = rev;
                }
                return regions::SETTINGS_BAR;
            }
        }
        if handle_drag {
            return 0;
        }
        let Some(mut source) = (!suppressed).then(|| self.settings_bar_source()).flatten() else {
            let cancelled = if self.canvas_bar.settings_key.is_some() { self.cancel_held_tool_contacts() } else { 0 };
            return cancelled | self.retire_settings_bar();
        };
        let mut trial = FilterBarKey::from_trial(self);
        let mut measure_hash = settings_measure_hash(source.items.iter().chain(&source.completion));
        let key_same = self.canvas_bar.settings_key.as_ref().is_some_and(|prev| {
            prev.key == source.key
                && prev.language == language
                && prev.toolbar == toolbar
                && match (&prev.trial, &trial) {
                    (Some(a), Some(b)) => a.same_context(b),
                    (None, None) => true,
                    _ => false,
                }
                && prev.measure_hash == measure_hash
                && prev.visible.iter().eq(source.items.iter().filter_map(|item| item.setting.as_ref()))
        });
        let mut retired = 0;
        if !key_same {
            if self.canvas_bar.settings_key.as_ref().is_some_and(|prev| prev.key != source.key) {
                retired |= self.clear_phone_bar_sheet(CanvasBarSlot::Settings);
            }
            if self.canvas_bar.settings_key.is_some() {
                retired = self.cancel_held_tool_contacts();
                if retired != 0 && let Some(next_source) = self.settings_bar_source() {
                    source = next_source;
                    trial = FilterBarKey::from_trial(self);
                    measure_hash = settings_measure_hash(source.items.iter().chain(&source.completion));
                }
            }
            self.canvas_bar.settings_key = Some(SettingsBarKey {
                key: source.key.clone(),
                language,
                toolbar,
                trial,
                visible: source.items.iter().filter_map(|item| item.setting.clone()).collect(),
                measure_hash,
            });
            self.canvas_bar.settings.generation += 1;
            retired |= self.invalidate_controls(control_offers::SurfaceMask::SETTINGS_BAR);
        } else if let Some(prev) = self.canvas_bar.settings_key.as_mut() {
            prev.trial = trial;
        }
        let context = CanvasBarContext {
            generation: self.canvas_bar.settings.generation,
            kind: CanvasBarKind::Settings,
        };
        if self.state.settings_bar.as_ref().is_some_and(|bar| {
            bar.context == context
                && bar.key.as_deref() == source.key.as_deref()
                && bar.mode == source.mode
                && bar.label.as_deref() == Some(source.label.as_str())
                && bar.items == source.items
                && bar.entries == source.entries
                && bar.completion == source.completion
                && bar.resettable == source.resettable
        }) {
            if source.items.iter().any(|item| item.menu == Some(CanvasBarMenu::Guides)) {
                self.sync_bar_offers(CanvasBarSlot::Settings);
            }
            return retired;
        }
        self.state.settings_bar = Some(CanvasBarView {
            context,
            key: source.key.map(Into::into),
            mode: source.mode,
            label: Some(source.label),
            items: source.items,
            entries: source.entries,
            completion: source.completion,
            resettable: source.resettable,
            placement: CanvasBarPlacement::BottomEdge,
            anchor: None,
        });
        self.sync_bar_offers(CanvasBarSlot::Settings);
        self.sync_phone_bound_sliders();
        retired | regions::SETTINGS_BAR
    }

    pub fn brush_loading(&self) -> Option<BrushLoadingView> {
        self.brush_loading_when(true)
    }

    pub fn brush_loading_when(&self, canvas_ready: bool) -> Option<BrushLoadingView> {
        let paint_ready = self.paint_ready();
        let backend = self.engine.backend();
        let snap_loading = self.painted_selections.snap_lifted()
            .then(|| backend.snap_loading_progress())
            .filter(|progress| progress.is_some() || !backend.object_weights_loaded());
        let brush_loading = !(paint_ready && canvas_ready)
            && !self.brush_unavailable()
            && self.state.layer_tools.tool == LayerCanvasTool::Paint;
        if snap_loading.is_none() && !brush_loading
            || self.rendering_suspended
            || self.workspace_read_only()
            || self.state.workspace.zen_mode
            || self.state.phone.hidden
            || self.filter_trial.is_some()
            || self.operation.active()
            || self.cropping()
            || self.content_bounds.baking()
            || self.targeted_curve.is_some()
            || self.rulers.matching.is_some()
            || self.rulers.prompt.is_some()
            || self.choosing_text_path()
            || self.choosing_balloon_target()
            || self.eyedropper.calibration.is_some()
            || self.state.canvas_bar.as_ref().is_some_and(|bar| {
                matches!(bar.context.kind, CanvasBarKind::Guide | CanvasBarKind::VectorPaths)
            })
        {
            return None;
        }
        let (label, progress) = if let Some(progress) = snap_loading {
            (MessageId::COMMON_LOADING_SNAP, progress)
        } else {
            let assets_pending = self.brush_assets_pending(self.paints_second_tip(self.selected_stroke_tool()));
            let progress = (!paint_ready && !assets_pending)
                .then(|| backend.brush_loading_progress(self.engine.document(), self.engine.brush(), self.engine.transform_preview().is_some()))
                .flatten();
            (MessageId::COMMON_LOADING_BRUSH, progress)
        };
        let progress = progress
            .filter(|&(_, total)| total >= 2)
            .map(|(done, total)| (f32::from(done) / f32::from(total)).clamp(0.0, 1.0));
        Some(BrushLoadingView { label, progress })
    }

    pub(super) fn inherit_canvas_bar_generations(&mut self, previous: &Self) {
        self.canvas_bar.command.generation = self.canvas_bar.command.generation.max(previous.canvas_bar.command.generation);
        self.canvas_bar.settings.generation = self.canvas_bar.settings.generation.max(previous.canvas_bar.settings.generation);
        self.canvas_bar.command.clear();
        self.canvas_bar.settings.clear();
        self.canvas_bar.key = None;
        self.canvas_bar.settings_key = None;
    }

    fn bar_label(&self, id: CommandId) -> std::sync::Arc<str> {
        let short = short_label(id, self.localization());
        if short.is_empty() {
            return short;
        }
        self.object_command_label(id).unwrap_or(short)
    }

    /// Mode choices collapse into a dropdown where the work area is narrow.
    fn canvas_bar_narrow(&self, kind: CanvasBarKind) -> bool {
        if self.canvas_bar.command.suppressed
            || self.canvas_bar.command.hold().is_some_and(|hold| hold != self.canvas_bar_hold())
            || self.workspace_drag.is_some()
            || self.workspace_tab_drag.is_some()
        {
            return self.canvas_bar.key.as_ref().is_some_and(|key| key.narrow);
        }
        kind.shortens()
            && self.logical_viewport.is_some_and(|viewport| self.layout(viewport).work_area.width < CANVAS_BAR_NARROW_WIDTH)
    }

    fn canvas_bar_item(&self, item: PlanItem) -> CanvasBarItem {
        let (id, label) = match item {
            PlanItem::Menu(menu) => return self.canvas_bar_menu_item(menu),
            PlanItem::RulerToggle(id, label, action, selected) => {
                return CanvasBarItem::from_item(
                    id,
                    ToolSetItem {
                        label: self.localization().text(label),
                        icon: "",
                        action: UiAction::Ruler { action },
                        tap_action: None,
                        selected,
                        enabled: true,
                        disabled_reason: None,
                        tooltip: None,
                        preview: None,
                        changed: false,
                    },
                    false,
                    false,
                );
            }
            PlanItem::Command(id) => (id, self.bar_label(id)),
            PlanItem::Button(id, label) => (id, self.localization().text(label)),
            PlanItem::EditText => {
                let shown_only = self.selected_text_shown_only() && self.selected_single_balloon().is_none();
                let button = ToolSetItem {
                    enabled: self.vector_paths_editable() && !shown_only, tooltip: None,
                    disabled_reason: shown_only.then(|| self.localization().text(MessageId::TEXT_SHOWN_ONLY)), label: self.localization().text(MessageId::TEXT_EDIT), icon: "text",
                    action: UiAction::Text { action: TextAction::Edit }, tap_action: None, selected: false, preview: None, changed: false,
                };
                return CanvasBarItem::from_item("text-edit", button, false, false);
            }
            PlanItem::BalloonAddTail => {
                let button = ToolSetItem {
                    enabled: self.vector_paths_editable(), tooltip: None, disabled_reason: None,
                    label: self.localization().text(MessageId::BALLOON_ADD_TAIL), icon: "balloon",
                    action: UiAction::Balloon { action: super::text_balloon::BalloonAction::AddTail },
                    tap_action: None, selected: false, preview: None, changed: false,
                };
                return CanvasBarItem::from_item("balloon-add-tail", button, false, false);
            }
            PlanItem::BalloonFit => {
                use super::text_balloon::{BALLOON_FIT_CHOICE, BalloonAction, BalloonFitChoice};
                let loc = self.localization();
                let current = self.selected_balloon_bar_values().map_or(BalloonFitChoice::Grow, |(f, ..)| f);
                let enabled = self.vector_paths_editable() && self.selected_balloon_text().is_some();
                let items: Vec<ToolSetItem> = BalloonFitChoice::ALL
                    .into_iter()
                    .map(|mode| ToolSetItem {
                        enabled, disabled_reason: None, tooltip: None,
                        label: loc.text(mode.label_id()), icon: "",
                        action: UiAction::Balloon { action: BalloonAction::SetFit { mode } },
                        tap_action: None, selected: mode == current, preview: None, changed: false,
                    })
                    .collect();
                let label = loc.text(current.label_id());
                return CanvasBarItem {
                    option: ToolOption::Choice {
                        id: BALLOON_FIT_CHOICE, label: label.clone(), segmented: false, labeled: false,
                        columns: None, beside: None, before: None, heading: None, reset: None, items,
                    },
                    label, accent: false, menu: None, icon: None, icon_only: false, separated: false, menu_enabled: None,
                    setting: Some(CanvasBarSetting { id: BALLOON_FIT_CHOICE.into(), face: CanvasBarFace::ChoiceWord, row: CanvasBarRow::Bottom, dot_roles: Vec::new() }),
                    reset_plan: None,
                };
            }
            PlanItem::BalloonMargin => {
                use super::text_balloon::{BALLOON_MARGIN_CHOICE, BalloonAction, balloon_margin_presets};
                let loc = self.localization();
                let (cur_px, em) = self.selected_balloon_bar_values().map_or_else(
                    || (self.balloon_margin_px().round().max(0.0) as u16, self.text_size()),
                    |(_, m, em, ..)| (m.round().max(0.0) as u16, em),
                );
                let enabled = self.vector_paths_editable() && self.selected_balloon_text().is_some();
                let mut args = crate::localization::FluentArgs::new();
                args.set("px", i64::from(cur_px));
                let label: std::sync::Arc<str> = loc.format(MessageId::BALLOON_MARGIN_PX, &args).into();
                let items: Vec<ToolSetItem> = balloon_margin_presets(em)
                    .into_iter()
                    .map(|px| ToolSetItem {
                        enabled, disabled_reason: None, tooltip: None,
                        label: format!("{px} px").into(), icon: "",
                        action: UiAction::Balloon { action: BalloonAction::SetMargin { px } },
                        tap_action: None, selected: px == cur_px, preview: None, changed: false,
                    })
                    .collect();
                return CanvasBarItem {
                    option: ToolOption::Choice {
                        id: BALLOON_MARGIN_CHOICE, label: label.clone(), segmented: false, labeled: false,
                        columns: None, beside: None, before: None, heading: None, reset: None, items,
                    },
                    label, accent: false, menu: None, icon: None, icon_only: false, separated: false, menu_enabled: None,
                    setting: Some(CanvasBarSetting { id: BALLOON_MARGIN_CHOICE.into(), face: CanvasBarFace::ChoiceWord, row: CanvasBarRow::Bottom, dot_roles: Vec::new() }),
                    reset_plan: None,
                };
            }
            PlanItem::LeaveVectorGroup => {
                let done = ToolSetItem {
                    enabled: true, disabled_reason: None, tooltip: None, label: self.localization().text(MessageId::COMMON_DONE), icon: "",
                    action: UiAction::Layer { action: LayerAction::LeaveVectorGroup }, tap_action: None, selected: false, preview: None, changed: false,
                };
                return CanvasBarItem::from_item("vector-group-done", done, false, true);
            }
            PlanItem::Divider => unreachable!("dividers mark the next item"),
        };
        let mut state = self.published_command(id).into_owned();
        if matches!(item, PlanItem::Button(CommandId::Move, MessageId::COMMON_DONE) | PlanItem::Button(_, MessageId::TOOLBAR_MASKED_COPY)) {
            state.icon = None;
        }
        CanvasBarItem {
            accent: matches!(
                id,
                CommandId::ApplyTransform | CommandId::CompleteSelection | CommandId::FinishPath | CommandId::ReturnToArtwork | CommandId::EditLayerContent
            ) || matches!(item, PlanItem::Button(CommandId::Move, MessageId::COMMON_DONE)),
            icon: matches!(item, PlanItem::Button(_, MessageId::TOOLBAR_CANCEL)).then_some("close"),
            icon_only: label.is_empty(),
            ..CanvasBarItem::plain(
                ToolOption::Action { checkable: state.checkable && matches!(item, PlanItem::Command(_)), state, menu: None },
                label,
            )
        }
    }

    fn canvas_bar_menu_item(&self, menu: CanvasBarMenu) -> CanvasBarItem {
        let current = match (menu, self.selected_ruler().map(|r| r.geometry)) {
            (CanvasBarMenu::Symmetry, Some(layer_core::RulerGeometry::Symmetry { mode, sections, .. })) => Some(self.symmetry_label(mode, sections)),
            (CanvasBarMenu::Perspective, Some(layer_core::RulerGeometry::Perspective(guide))) => Some(self.perspective_label(guide.active_preset())),
            (CanvasBarMenu::EdgeView, _) => (!self.canvas_bar_narrow(CanvasBarKind::RefineEdge)).then(|| menu.label(self.localization())),
            _ => menu.shown().iter().find(|&&id| self.published_command(id).selected).map(|&id| self.bar_label(id)),
        };
        CanvasBarItem {
            icon_only: current.is_none() && menu.icon().is_some(),
            menu: Some(menu),
            icon: menu.icon(),
            ..CanvasBarItem::plain(
                match menu.primary() {
                    Some(id) => self.canvas_bar_item(PlanItem::Command(id)).option,
                    None => ToolOption::Choice {
                        id: menu.id(),
                        label: menu.label(self.localization()),
                        segmented: false, labeled: false,
                        columns: None,
                        beside: None,
                        before: None, heading: None, reset: None,
                        items: Vec::new(),
                    },
                },
                current.unwrap_or_else(|| menu.label(self.localization())),
            )
        }
    }

    fn near_object_bar(&self) -> bool {
        self.state.canvas_bar.as_ref().is_some_and(|b| b.placement == CanvasBarPlacement::NearObject)
    }

    pub(super) fn canvas_bar_camera_moved(&mut self) {
        if self.near_object_bar() {
            self.canvas_bar.command.hides = self.canvas_bar.command.hides.wrapping_add(1);
        }
    }

    /// Changes whenever hosts must hide the canvas bar, and is odd while it
    /// must stay hidden. A hidden bar returns once an even value has held for
    /// `CANVAS_BAR_REAPPEAR_MS`.
    pub fn canvas_bar_hold(&self) -> u32 {
        let contact = self.canvas_bar_contact() && (self.state.canvas_bar.is_none() || self.near_object_bar());
        self.canvas_bar.command.hides.wrapping_mul(2) | u32::from(contact)
    }

    pub fn settings_bar_hold(&self) -> u32 {
        self.canvas_bar.settings.hides.wrapping_mul(2)
    }

    fn bar_hold_for(&self, slot: CanvasBarSlot) -> u32 {
        match slot { CanvasBarSlot::Command => self.canvas_bar_hold(), CanvasBarSlot::Settings => self.settings_bar_hold() }
    }

    pub fn bar_view(&self, slot: CanvasBarSlot) -> Option<&CanvasBarView> {
        match slot { CanvasBarSlot::Command => self.state.canvas_bar.as_ref(), CanvasBarSlot::Settings => self.state.settings_bar.as_ref() }
    }

    pub fn bar_presentation(&self, slot: CanvasBarSlot) -> Option<&CanvasBarPresentation> {
        self.canvas_bar.slot(slot).presentation.as_ref()
    }

    pub fn settings_bar_presentation(&self) -> Option<&CanvasBarPresentation> {
        self.canvas_bar.settings.presentation.as_ref()
    }

    pub fn settings_bar_fit(&self) -> Option<&SettingsBarFit> {
        self.canvas_bar.settings.fit.as_ref()
    }

    pub(super) fn canvas_bar_holds_changed(&self) -> bool {
        CanvasBarSlot::ALL.into_iter().any(|slot| {
            self.bar_presentation(slot).map(|value| value.hold) != self.bar_view(slot).map(|_| self.bar_hold_for(slot))
        })
    }

    pub(crate) fn hide_canvas_bar_from_menu(&mut self, action: UiAction) -> Result<UiChange, String> {
        let was_on = self.state.workspace.layout.canvas_bar;
        let mut change = self.dispatch(action)?;
        if was_on && !self.state.workspace.layout.canvas_bar {
            self.notify_canvas_bar_hidden();
            let regions = self.notice_regions();
            if regions != 0 {
                change = change.merged(self.changed(regions, false));
            }
        }
        Ok(change)
    }

    pub(crate) fn canvas_bar_menu_sections(&self, menu: CanvasBarMenu) -> Vec<Vec<ContextMenuItem>> {
        let command = |id: CommandId| {
            let state = self.published_command(id);
            ContextMenuItem { enabled: state.enabled, ..ContextMenuItem::command(state.label.as_ref(), UiAction::Invoke { command: id }) }
        };
        let commands = |ids: &[CommandId]| ids.iter().map(|&id| self.bar_command_item(id)).collect::<Vec<_>>();
        let sections = match menu {
            CanvasBarMenu::Copy => vec![
                commands(&[CommandId::CopySelectionToLayer, CommandId::CutSelectionToLayer]),
                commands(&[CommandId::Copy, CommandId::CopyMerged, CommandId::Cut]),
            ],
            CanvasBarMenu::Mask => self.mask_menu_sections(),
            CanvasBarMenu::WarpGrid => vec![
                commands(&WARP_GRIDS),
                commands(ToolActionGroup::TransformWarpSplit.commands()),
                commands(&[CommandId::WarpResetGrid]),
            ],
            CanvasBarMenu::Refine => vec![
                self.refine_items(None),
                vec![ContextMenuItem {
                    label: short_label(CommandId::TransformSelectionOutline, self.localization()).to_string(),
                    ..command(CommandId::TransformSelectionOutline)
                }],
            ],
            CanvasBarMenu::Adjust => vec![self.selection_filter_items()],
            CanvasBarMenu::FromLayerOpacity | CanvasBarMenu::FromLayerMask => {
                let doc = self.engine.document();
                let mask = menu == CanvasBarMenu::FromLayerMask;
                self.selection_masks.artwork().or(doc.working.occurrence)
                    .and_then(|id| doc.scene().occurrence(id).map(|occ| (id, occ)))
                    .filter(|(_, occ)| if mask { occ.mask.is_some() } else { matches!(occ.kind(), LayerKind::Paint | LayerKind::Object) })
                    .map(|(id, _)| vec![self.coverage_menu_items(occurrence_token(id), mask)])
                    .unwrap_or_default()
            }
            CanvasBarMenu::LoadSelection => {
                let items = self.saved_selection_menu_items();
                if items.is_empty() { Vec::new() } else { vec![items] }
            }
            CanvasBarMenu::ReplaceSelectionLayer => {
                let items = self.replace_selection_menu_items();
                if items.is_empty() { Vec::new() } else { vec![items] }
            }
            CanvasBarMenu::EdgeView => vec![self.edge_views().into_iter().map(|id| ContextMenuItem { label: self.bar_label(id).to_string(), ..self.bar_command_item(id) }).collect()],
            CanvasBarMenu::Symmetry => self.symmetry_menu(),
            CanvasBarMenu::Perspective => self.perspective_menu(),
            CanvasBarMenu::Guides => self.brush_guides_menu_sections(),
            CanvasBarMenu::EditShape => self.active_recent_snap().map(|snap| {
                vec![snap.set.candidates.iter().enumerate().map(|(index, candidate)| ContextMenuItem {
                    selected: Some(index == snap.set.chosen),
                    exclusive: true,
                    ..ContextMenuItem::command(
                        super::vector_lines::snapped_kind_label(candidate.kind, self.localization()).as_ref(),
                        UiAction::ChooseSnappedShape { index },
                    )
                }).collect()]
            }).unwrap_or_default(),
        };
        ContextMenu { title: menu.label(self.localization()).to_string(), sections }
            .with_shortcuts(&self.state.settings, self.state.platform)
            .sections
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CanvasBarSide {
    Below,
    Above,
    BottomEdge,
}

/// Natural sizes of the host's bar controls, in logical pixels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CanvasBarMeasure {
    pub context: CanvasBarContext,
    #[serde(default)]
    pub label: f32,
    pub items: Vec<f32>,
    pub completion: Vec<f32>,
    pub more: f32,
    pub height: f32,
    pub gap: f32,
    pub padding: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct CanvasBarGeometry {
    viewport: [f32; 2],
    area: Bounds,
    widened: bool,
    obstacles: Vec<Bounds>,
    compact_edges: Vec<crate::CompactEdgeStrip>,
    settings_rect: Option<Bounds>,
    protected: Vec<[f32; 2]>,
    placement: CanvasBarPlacement,
    position: SettingsBarPosition,
    measure: CanvasBarMeasure,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CanvasBarPresentation {
    pub context: CanvasBarContext,
    pub hold: u32,
    pub layout: Option<CanvasBarLayout>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub suppressed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct CanvasBarLayout {
    pub bounds: Bounds,
    /// Leading items shown on the bar; the rest are in More.
    pub items: usize,
    pub side: CanvasBarSide,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add_divider_before: Option<usize>,
}

pub const CANVAS_BAR_MARGIN: f32 = 12.;
pub const CANVAS_BAR_NARROW_WIDTH: f32 = 600.;
const CANVAS_BAR_CAPTION_MIN: f32 = 60.;
/// Share of the free area an object may cover before the bar moves to the bottom edge.
pub const CANVAS_BAR_COVERAGE_LIMIT: f32 = 0.6;
/// Idle time after a contact or camera change before a hidden bar returns.
pub const CANVAS_BAR_REAPPEAR_MS: u32 = 180;

fn intersect(a: Bounds, b: Bounds) -> Option<Bounds> {
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > x && bottom > y).then_some(Bounds { x, y, width: right - x, height: bottom - y })
}

/// Below the protected object, else above it, else centred on the bottom edge.
pub fn place_canvas_bar(
    area: Bounds,
    obstacles: &[Bounds],
    protected: Option<Bounds>,
    size: [f32; 2],
    placement: CanvasBarPlacement,
) -> (Bounds, CanvasBarSide) {
    let margin = CANVAS_BAR_MARGIN;
    let [width, height] = [size[0].min(area.width - 2. * margin).max(0.), size[1]];
    let clamp_x = |x: f32| x.clamp(area.x + margin, (area.x + area.width - margin - width).max(area.x + margin));
    let bottom = Bounds {
        x: clamp_x(area.x + (area.width - width) * 0.5),
        y: area.y + area.height - margin - height,
        width,
        height,
    };
    let edge = (bottom, CanvasBarSide::BottomEdge);
    if placement == CanvasBarPlacement::BottomEdge || area.width < CANVAS_BAR_NARROW_WIDTH {
        return edge;
    }
    let Some(object) = protected else {
        return edge;
    };
    let Some(visible) = intersect(object, area) else {
        return edge;
    };
    if visible.width * visible.height > CANVAS_BAR_COVERAGE_LIMIT * area.width * area.height {
        return edge;
    }
    let x = clamp_x(visible.x + (visible.width - width) * 0.5);
    let fits = |y: f32| {
        let bar = Bounds { x, y, width, height };
        y >= area.y + margin
            && y + height <= area.y + area.height - margin
            && obstacles.iter().all(|o| intersect(bar, *o).is_none())
    };
    let below = object.y + object.height + margin;
    let above = object.y - margin - height;
    if fits(below) {
        (Bounds { x, y: below, width, height }, CanvasBarSide::Below)
    } else if fits(above) {
        (Bounds { x, y: above, width, height }, CanvasBarSide::Above)
    } else {
        edge
    }
}

fn fitted_items(measure: &CanvasBarMeasure, width: f32) -> usize {
    (1..=measure.items.len()).take_while(|&shown| bar_width(measure, shown) <= width).count()
}

pub(super) fn fitted_bar(measure: &CanvasBarMeasure, width: f32) -> (usize, f32) {
    let shown = fitted_items(measure, width);
    let bare = CanvasBarMeasure { label: 0., ..measure.clone() };
    if shown > 0 || measure.label == 0. || fitted_items(&bare, width) == 0 { return (shown, bar_width(measure, shown)); }
    let first = bar_width(&bare, 1);
    (1, if width - first >= CANVAS_BAR_CAPTION_MIN { width } else { first })
}

fn bar_width(measure: &CanvasBarMeasure, shown: usize) -> f32 {
    let gap = measure.gap;
    let label = if measure.label > 0. { measure.label + gap } else { 0. };
    2. * measure.padding
        + label
        + measure.items[..shown].iter().map(|w| w + gap).sum::<f32>()
        + measure.more
        + measure.completion.iter().map(|w| w + gap).sum::<f32>()
}

fn add_divider_index(bar: &CanvasBarView, measure: &CanvasBarMeasure, width: f32, shown: usize) -> Option<usize> {
    if bar.key.as_deref() != Some(SELECTION_BAR_KEY) || shown < 2 {
        return None;
    }
    let extra = TOOLBAR_DIVIDER_SIZE + measure.gap;
    (1..shown).rev().find(|&k| {
        bar.items.get(k).is_some_and(|item| !item.separated) && bar_width(measure, k + 1) + extra <= width
    })
}

fn menu_sections_enabled(sections: &[Vec<ContextMenuItem>]) -> bool {
    sections.iter().flatten().any(|item| {
        item.enabled && (item.action.is_some() || menu_sections_enabled(&item.sections))
    })
}

pub(crate) fn floating_obstacles(resolved: &ResolvedLayout) -> Vec<Bounds> {
    resolved.groups.iter().filter(|g| g.floating).map(|g| g.bounds).collect()
}

impl<R: CanvasRenderer> UiSession<R> {
    pub(super) fn canvas_covers(&self) -> Vec<Bounds> {
        let Some(viewport) = self.logical_viewport else { return Vec::new() };
        let resolved = self.layout(viewport);
        let bars = CanvasBarSlot::ALL.into_iter().filter_map(|slot| Some(self.bar_presentation(slot)?.layout?.bounds));
        let sliders = resolved.phone.iter().flat_map(|phone| [phone.size, phone.strength]).filter(|slider| slider.width > 0. && slider.height > 0.);
        floating_obstacles(&resolved).into_iter().chain(bars).chain(sliders).collect()
    }

    fn canvas_bar_area(&self, layout: &ResolvedLayout, viewport: [f32; 2], widen_to: Option<f32>) -> Bounds {
        let mut area = settings_bar_area(layout);
        if let Some(width) = widen_to && area.width < width + 2. * CANVAS_BAR_MARGIN {
            area.x = 0.;
            area.width = viewport[0];
        }
        area
    }

    fn canvas_bar_protected_points(&self, kind: CanvasBarKind) -> Vec<[f32; 2]> {
        match kind {
            CanvasBarKind::Placement | CanvasBarKind::Transform => match self.transform_hull() {
                Some(hull) => self.transform_handle_points().into_iter().chain(hull).collect(),
                None => self.object_handle_points(),
            },
            CanvasBarKind::Polygon
            | CanvasBarKind::Picker
            | CanvasBarKind::QuickMask
            | CanvasBarKind::SelectionLayer
            | CanvasBarKind::LayerMask
            | CanvasBarKind::Crop
            | CanvasBarKind::RefineEdge
            | CanvasBarKind::Guide
            | CanvasBarKind::Settings => Vec::new(),
            CanvasBarKind::Selection | CanvasBarKind::CloneSource | CanvasBarKind::VectorPaths | CanvasBarKind::VectorPoints | CanvasBarKind::VectorSnap => {
                let [x0, y0, x1, y1] = match kind {
                    CanvasBarKind::Selection => match self.canvas_bar.selection.as_ref().and_then(|s| s.1) { Some(bounds) => bounds, None => return Vec::new() },
                    CanvasBarKind::CloneSource => match self.clone_disc_bounds() { Some(bounds) => bounds, None => return Vec::new() },
                    CanvasBarKind::VectorSnap => match self.recent_snap_bounds() { Some(bounds) => bounds, None => return Vec::new() },
                    _ => match self.selected_vector_bounds().or_else(|| self.vector_group_scope_bounds()) { Some(bounds) => bounds, None => return Vec::new() },
                };
                let to_logical = self.document_to_logical();
                [[x0, y0], [x1, y0], [x1, y1], [x0, y1]].map(|[x, y]| to_logical(Point { x, y })).to_vec()
            }
        }
    }

    fn canvas_bar_protected_bounds(points: &[[f32; 2]]) -> Option<Bounds> {
        if points.is_empty() { return None; }
        let b = Rect::around(points.iter().map(|&[x, y]| Point { x, y }))
            .outset(crate::session::rulers::HIT_DISTANCE);
        (!b.is_empty()).then_some(Bounds {
            x: b.min.x,
            y: b.min.y,
            width: b.max.x - b.min.x,
            height: b.max.y - b.min.y,
        })
    }

    pub(super) fn canvas_bar_retained_narrow(&self) -> Option<(CanvasBarKind, bool)> {
        self.canvas_bar.key.as_ref().map(|key| (key.kind, key.narrow))
    }

    pub(super) fn canvas_bar_viewport_changed(&self) -> bool {
        CanvasBarSlot::ALL.into_iter().any(|slot| {
            let state = self.canvas_bar.slot(slot);
            state.measure.is_some() && state.geometry.as_ref().map(|geometry| geometry.viewport) != self.logical_viewport
        })
    }

    pub fn canvas_bar_presentation(&self) -> Option<&CanvasBarPresentation> {
        self.canvas_bar.command.presentation.as_ref()
    }

    fn refresh_slot(
        &mut self,
        slot: CanvasBarSlot,
        resolved: Option<&ResolvedLayout>,
        computed: &mut Option<ResolvedLayout>,
        settings_rect: Option<Bounds>,
        layout_changed: bool,
    ) -> bool {
        let previous = self.canvas_bar.slot(slot).presentation;
        let Some((context, placement, item_len, completion_len)) = self
            .bar_view(slot)
            .map(|bar| (bar.context, bar.placement, bar.items.len(), bar.completion.len()))
        else {
            return self.canvas_bar.slot_mut(slot).clear();
        };
        let mut hold = self.bar_hold_for(slot);
        if previous.is_some_and(|old| old.context == context && old.hold % 2 == 1) && hold.is_multiple_of(2) {
            self.canvas_bar.slot_mut(slot).hides = self.canvas_bar.slot(slot).hides.wrapping_add(1);
            hold = self.bar_hold_for(slot);
        }
        let at_settings = placement == CanvasBarPlacement::ToolSettings;
        let state = self.canvas_bar.slot_mut(slot);
        if state.hold().is_some_and(|old| old != hold) || hold % 2 == 1 {
            state.suppressed = true;
        }
        if state.measure.as_ref().is_some_and(|m| m.context != context || m.items.len() != item_len || m.completion.len() != completion_len) {
            state.measure = None;
        }
        if previous.is_some_and(|old| old.context != context) || state.measure.is_none() {
            state.geometry = None;
            state.fit = None;
        }
        let dragging_workspace = self.workspace_drag.is_some() || self.workspace_tab_drag.is_some();
        let ready_measure = self.canvas_bar.slot(slot).measured_when_ready(Clone::clone);
        let geometry = ready_measure.and_then(|measure| {
            let viewport = self.logical_viewport?;
            let (area, widened, obstacles, compact_edges) = if ((!layout_changed && resolved.is_none()) || dragging_workspace)
                && previous.and_then(|value| value.layout).is_some()
                && let Some(prev) = self
                    .canvas_bar
                    .slot(slot)
                    .geometry
                    .as_ref()
                    .filter(|prev| prev.viewport == viewport && prev.measure == measure)
            {
                (prev.area, prev.widened, prev.obstacles.clone(), prev.compact_edges.clone())
            } else {
                let resolved = match resolved {
                    Some(layout) => layout,
                    None => computed.get_or_insert_with(|| self.layout(viewport)),
                };
                let widen_to = (!slot.is_settings() && !at_settings).then(|| bar_width(&measure, measure.items.len().min(1)));
                let area = self.canvas_bar_area(resolved, viewport, widen_to);
                let widened = !slot.is_settings() && area.width > resolved.work_area.width;
                let obstacles = floating_obstacles(resolved);
                (area, widened, obstacles, resolved.compact_edges.clone())
            };
            Some(CanvasBarGeometry {
                viewport,
                area,
                widened,
                obstacles,
                compact_edges,
                settings_rect: (!slot.is_settings()).then_some(settings_rect).flatten(),
                protected: if !slot.is_settings() && placement == CanvasBarPlacement::NearObject {
                    self.canvas_bar_protected_points(context.kind)
                } else {
                    Vec::new()
                },
                placement: if !slot.is_settings() && widened {
                    CanvasBarPlacement::BottomEdge
                } else {
                    placement
                },
                position: if slot.is_settings() || at_settings {
                    self.state.workspace.layout.settings_bar_position
                } else {
                    SettingsBarPosition::BottomCenter
                },
                measure,
            })
        });
        let layout = match geometry {
            None => {
                if self.canvas_bar.slot(slot).suppressed {
                    self.canvas_bar.slot_mut(slot).fit = None;
                }
                None
            }
            Some(geometry) if self.canvas_bar.slot(slot).geometry.as_ref() == Some(&geometry) => {
                previous.and_then(|value| value.layout)
            }
            Some(geometry) => {
                let avail = geometry.area.width - 2. * CANVAS_BAR_MARGIN;
                let (bounds, shown, side, next_fit) = if slot.is_settings() {
                    let bar = self.state.settings_bar.as_ref().unwrap();
                    let resolved_ref = match resolved {
                        Some(layout) => layout,
                        None => computed.get_or_insert_with(|| self.layout(geometry.viewport)),
                    };
                    let (layout, fit) = place_settings_bar(bar, &geometry.measure, resolved_ref);
                    (layout.bounds, layout.items, layout.side, Some(fit))
                } else if at_settings {
                    let measure = &geometry.measure;
                    let (shown, width) = fitted_bar(measure, avail);
                    let resolved = match resolved {
                        Some(layout) => layout,
                        None => computed.get_or_insert_with(|| self.layout(geometry.viewport)),
                    };
                    (place_settings_bar_box([width, measure.height], resolved), shown, CanvasBarSide::BottomEdge, None)
                } else {
                    let measure = &geometry.measure;
                    let (shown, width) = fitted_bar(measure, avail);
                    let mut obstacles = geometry.obstacles.clone();
                    obstacles.extend(geometry.settings_rect);
                    let (mut bounds, side) = place_canvas_bar(
                        geometry.area,
                        &obstacles,
                        Self::canvas_bar_protected_bounds(&geometry.protected),
                        [width, measure.height],
                        geometry.placement,
                    );
                    if side == CanvasBarSide::BottomEdge {
                        let resolved = match resolved {
                            Some(layout) => layout,
                            None => computed.get_or_insert_with(|| self.layout(geometry.viewport)),
                        };
                        bounds = settings::place_edge_bar(geometry.area, geometry.widened, geometry.settings_rect, [width, measure.height], resolved);
                    }
                    (bounds, shown, side, None)
                };
                let add_divider_before = (!slot.is_settings())
                    .then(|| self.state.canvas_bar.as_ref().and_then(|bar| add_divider_index(bar, &geometry.measure, avail, shown)))
                    .flatten();
                let state = self.canvas_bar.slot_mut(slot);
                state.geometry = Some(geometry);
                state.fit = next_fit;
                Some(CanvasBarLayout { bounds, items: shown, side, add_divider_before })
            }
        };
        let state = self.canvas_bar.slot_mut(slot);
        let suppressed = state.suppressed;
        state.presentation = Some(CanvasBarPresentation { context, hold, layout, suppressed });
        state.presentation != previous
    }

    pub(super) fn refresh_canvas_bar_presentation(&mut self, resolved: Option<&ResolvedLayout>, layout_changed: bool) -> bool {
        let mut computed = None;
        let previous_settings_rect = self.canvas_bar.settings.presentation.and_then(|p| p.layout).map(|l| l.bounds);
        let settings_changed = self.refresh_slot(CanvasBarSlot::Settings, resolved, &mut computed, None, layout_changed);
        let settings_rect = self.canvas_bar.settings.presentation
            .filter(|p| !p.suppressed)
            .and_then(|p| p.layout.map(|l| l.bounds).or(previous_settings_rect));
        let command_changed = self.refresh_slot(CanvasBarSlot::Command, resolved, &mut computed, settings_rect, layout_changed);
        settings_changed || command_changed
    }

    pub(super) fn measure_canvas_bar(&mut self, measure: CanvasBarMeasure) -> Result<UiChange, String> {
        if !measure.items.iter().chain(&measure.completion).copied().chain([measure.label, measure.more, measure.height, measure.gap, measure.padding]).all(|value| value.is_finite() && value >= 0.) {
            return Err("Invalid canvas bar measurement".into());
        }
        let slot = measure.context.kind.slot();
        if self.bar_view(slot).is_none_or(|bar| bar.context != measure.context
            || bar.items.len() != measure.items.len() || bar.completion.len() != measure.completion.len()) {
            return Ok(self.changed(0, false));
        }
        if self.canvas_bar.slot(slot).measure.as_ref() == Some(&measure) {
            return Ok(self.changed(0, false));
        }
        self.canvas_bar.slot_mut(slot).measure = Some(measure);
        Ok(self.changed(regions::CANVAS_BAR_GEOMETRY, false))
    }

    pub(super) fn reveal_canvas_bar(&mut self, context: CanvasBarContext, hold: u32) -> Result<UiChange, String> {
        let slot = context.kind.slot();
        if hold % 2 == 1 || hold != self.bar_hold_for(slot) || self.bar_view(slot).is_none_or(|bar| bar.context != context)
            || !self.canvas_bar.slot(slot).suppressed {
            return Ok(self.changed(0, false));
        }
        let state = self.canvas_bar.slot_mut(slot);
        state.suppressed = false;
        state.geometry = None;
        let resolved = self.logical_viewport.map(|viewport| self.layout(viewport));
        Ok(self.changed_with_canvas_bar_layout(regions::CANVAS_BAR_GEOMETRY, false, resolved))
    }

    /// The menu of a bar choice or bar menu shown as a dropdown.
    pub fn canvas_bar_choice_menu(&self, context: CanvasBarContext, id: &str) -> Option<ContextMenu> {
        let bar = self.bar_view(context.kind.slot()).filter(|bar| bar.context == context)?;
        let item = bar.items.iter()
            .chain(bar.entries.iter().filter(|e| !e.visible).filter_map(|e| e.item.as_ref()))
            .chain(&bar.completion)
            .find(|item| match item.menu {
                Some(menu) => menu.id() == id,
                None => item.setting_id() == Some(id) || matches!(&item.option, ToolOption::Choice { id: choice, .. } | ToolOption::Checklist { id: choice, .. } if *choice == id),
            })?;
        self.canvas_bar_item_menu(context, item)
    }

    fn wrap_bar_menu_action(&self, surface: ControlSurface, action: UiAction) -> Option<UiAction> {
        self.controls.offers(surface)?.wrap_action(action)
    }

    pub(crate) fn canvas_bar_item_menu(&self, context: CanvasBarContext, item: &CanvasBarItem) -> Option<ContextMenu> {
        let surface = if context.kind.is_settings() { ControlSurface::SettingsBar } else { ControlSurface::CanvasBar };
        let wrap = |action: UiAction| self.wrap_bar_menu_action(surface, action);
        if let Some(menu) = item.menu {
            return Some(ContextMenu {
                title: menu.label(self.localization()).to_string(),
                sections: wrap_sections(self.canvas_bar_menu_sections(menu), &wrap),
            });
        }
        match &item.option {
            ToolOption::Choice { id, label, items, .. } => {
                let ways = match *id {
                    "text-align" => self.state.tool_extra.iter().find_map(|option| match option { ToolOption::Choice { id: "text-flow", items, .. } => Some(items.clone()), _ => None }),
                    "text-bend-style" => self.text_bend_ways(),
                    _ => None,
                };
                let mut sections: Vec<_> = [Some(items), ways.as_ref()].into_iter().flatten().map(|items| choice_items(items, true, &wrap)).collect();
                if *id == "text-align" && self.typing.open() {
                    let allowed = self.typing.reading_allowed();
                    let action = allowed.then(|| wrap(UiAction::Text { action: TextAction::OpenReading })).flatten();
                    sections.push(vec![ContextMenuItem {
                        enabled: action.is_some(),
                        hint: "F2".into(),
                        action,
                        ..ContextMenuItem::submenu(self.localization().text(MessageId::TEXT_READING_ACTION).as_ref(), Vec::new())
                    }]);
                }
                Some(ContextMenu { title: label.to_string(), sections })
            }
            ToolOption::Checklist { label, items, .. } => {
                Some(ContextMenu { title: label.to_string(), sections: vec![choice_items(items, false, &wrap)] })
            }
            ToolOption::Property { layer, control, .. } if !control.is_picker() => match &control.kind {
                PropertyKind::Choice { options } => {
                    let selected = match control.value { layer_core::EffectValue::Choice(i) => i as usize, _ => 0 };
                    let items = options.iter().enumerate().map(|(i, opt)| {
                        let raw = UiAction::Effect {
                            action: EffectAction::Set {
                                layer: *layer,
                                key: control.key.clone(),
                                value: layer_core::EffectValue::Choice(i as u32),
                            },
                        };
                        let action = (!control.disabled).then(|| wrap(raw)).flatten();
                        ContextMenuItem {
                            selected: Some(i == selected),
                            exclusive: true,
                            enabled: !control.disabled && action.is_some(),
                            action,
                            ..ContextMenuItem::submenu(opt.as_ref(), Vec::new())
                        }
                    }).collect();
                    Some(ContextMenu { title: control.label.clone(), sections: vec![items] })
                }
                _ => None,
            },
            _ => None,
        }
    }

    pub fn canvas_bar_menu(&self, context: CanvasBarContext, shown: usize) -> Option<ContextMenu> {
        if context.kind.is_settings() || context.kind == CanvasBarKind::Picker {
            return None;
        }
        let bar = self.state.canvas_bar.as_ref().filter(|bar| bar.context == context && !bar.has_drawer())?;
        let wrap = |action: UiAction| self.wrap_bar_menu_action(ControlSurface::CanvasBar, action);
        let overflow = bar.items.iter().skip(shown).flat_map(|item| match (&item.option, item.menu) {
            (_, Some(menu)) => vec![ContextMenuItem::submenu(
                menu.label(self.localization()).as_ref(),
                wrap_sections(self.canvas_bar_menu_sections(menu), &wrap),
            )],
            (ToolOption::Action { state, checkable, .. }, None) => {
                let action = state.enabled.then(|| wrap(UiAction::Invoke { command: state.id })).flatten();
                vec![ContextMenuItem {
                    selected: checkable.then_some(state.selected),
                    enabled: state.enabled && action.is_some(),
                    action,
                    ..ContextMenuItem::submenu(state.label.as_ref(), Vec::new())
                }]
            }
            (ToolOption::Button { item, .. }, None) => {
                let action = item.enabled.then(|| wrap(item.action.clone())).flatten();
                vec![ContextMenuItem {
                    selected: None,
                    enabled: item.enabled && action.is_some(),
                    action,
                    ..ContextMenuItem::submenu(item.label.as_ref(), Vec::new())
                }]
            }
            (ToolOption::Choice { segmented: true, label, items, .. }, None) if items.len() == 1 && *label == items[0].label => {
                let choice = &items[0];
                let action = choice.enabled.then(|| wrap(choice.action.clone())).flatten();
                vec![ContextMenuItem {
                    selected: Some(choice.selected),
                    enabled: choice.enabled && action.is_some(),
                    action,
                    ..ContextMenuItem::submenu(choice.label.as_ref(), Vec::new())
                }]
            }
            (ToolOption::Choice { label, items, .. } | ToolOption::Checklist { label, items, .. }, None) => {
                vec![ContextMenuItem::submenu(label.as_ref(), vec![choice_items(items, matches!(item.option, ToolOption::Choice { .. }), &wrap)])]
            }
            (ToolOption::Gradient(_) | ToolOption::Property { .. } | ToolOption::Levels(_) | ToolOption::Numeric(_) | ToolOption::Range { .. }, None) => Vec::new(),
        });
        let toggle = ContextMenuItem {
            selected: Some(self.state.workspace.layout.canvas_bar),
            action: wrap(UiAction::Invoke { command: CommandId::ShowCanvasActionBar }),
            enabled: true,
            ..ContextMenuItem::submenu(CommandId::ShowCanvasActionBar.localized_label(self.localization()).as_ref(), Vec::new())
        };
        let raw_extras = self.canvas_bar_more_raw_sections(bar.context);
        let context_sections = self.canvas_bar_more_context_sections(bar.context.kind);
        let menus: Vec<_> = bar.items.iter().filter_map(|item| item.menu).map(|menu| self.canvas_bar_menu_sections(menu)).collect();
        let offered: Vec<&UiAction> = menus.iter().flat_map(|sections| menu_actions(sections)).chain(menu_actions(&raw_extras)).collect();
        let remaining = without_offered(context_sections, &|action| {
            let raw = action.unscoped();
            bar.action(bar.items.len(), raw).is_some() || offered.iter().any(|item| item.unscoped() == raw)
        });
        let mut sections = vec![overflow.collect::<Vec<_>>()];
        let editor_groups = self.canvas_bar_editor_group_items(bar.context);
        if !editor_groups.is_empty() {
            sections.push(editor_groups);
        }
        sections.extend(wrap_sections(raw_extras, &wrap));
        sections.extend(wrap_sections(remaining, &wrap));
        sections.push(vec![toggle]);
        Some(
            ContextMenu {
                title: self.localization().text(MessageId::TOOLBAR_MORE).to_string(),
                sections,
            }
            .with_shortcuts(&self.state.settings, self.state.platform),
        )
    }
}

fn wrap_sections(sections: Vec<Vec<ContextMenuItem>>, wrap: &impl Fn(UiAction) -> Option<UiAction>) -> Vec<Vec<ContextMenuItem>> {
    sections
        .into_iter()
        .map(|section| {
            section
                .into_iter()
                .map(|item| {
                    let action = item.action.and_then(|a| if item.enabled { wrap(a) } else { None });
                    ContextMenuItem {
                        enabled: item.enabled && (action.is_some() || !item.sections.is_empty()),
                        action,
                        sections: wrap_sections(item.sections, wrap),
                        ..item
                    }
                })
                .collect()
        })
        .collect()
}

fn without_offered(sections: Vec<Vec<ContextMenuItem>>, offered: &impl Fn(&UiAction) -> bool) -> Vec<Vec<ContextMenuItem>> {
    sections
        .into_iter()
        .map(|section| {
            section
                .into_iter()
                .filter_map(|item| {
                    if item.sections.is_empty() {
                        return item.action.as_ref().is_none_or(|action| !offered(action)).then_some(item);
                    }
                    let sections = without_offered(item.sections, offered);
                    (!sections.is_empty()).then_some(ContextMenuItem { sections, ..item })
                })
                .collect::<Vec<_>>()
        })
        .filter(|section| !section.is_empty())
        .collect()
}

fn menu_actions(sections: &[Vec<ContextMenuItem>]) -> Box<dyn Iterator<Item = &UiAction> + '_> {
    Box::new(sections.iter().flatten().flat_map(|item| item.action.iter().chain(menu_actions(&item.sections))))
}

fn choice_items(items: &[ToolSetItem], exclusive: bool, wrap: &impl Fn(UiAction) -> Option<UiAction>) -> Vec<ContextMenuItem> {
    items
        .iter()
        .map(|i| {
            let action = i.enabled.then(|| wrap(i.action.clone())).flatten();
            ContextMenuItem {
                selected: Some(i.selected),
                exclusive,
                enabled: i.enabled && action.is_some(),
                action,
                ..ContextMenuItem::submenu(i.label.as_ref(), Vec::new())
            }
        })
        .collect()
}
