use crate::brush_settings::BrushValues;
use crate::localization::{Localizer, MessageId};
use crate::toolbar_preview::SliderBookmarks;
use crate::tools::{self, Tool, ToolGroup, ToolMemory, OWN_BRUSH_FIRST};
use crate::UiAction;
use layer_core::authored::PortableId;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;

pub const OWN_SET_FIRST: u32 = 1;
pub const MAX_RECENT_BRUSHES: usize = 8;
pub const SET_NAME_LIMIT: usize = 60;
const MAX_HISTORY_STEPS: usize = 200;

pub const LIBRARY_TOOLS: [Tool; 8] = [
    Tool::Pen, Tool::Pencil, Tool::Brush, Tool::Airbrush,
    Tool::Eraser, Tool::Blend, Tool::Liquify, Tool::Clone,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushSetFamily {
    Drawing,
    Sculpt,
}

impl BrushSetFamily {
    pub const ALL: [Self; 2] = [Self::Drawing, Self::Sculpt];

    pub fn of_tool(tool: Tool) -> Option<Self> {
        match library_tool(tool) {
            Tool::Pen | Tool::Pencil | Tool::Brush | Tool::Airbrush => Some(Self::Drawing),
            Tool::Blend | Tool::Liquify | Tool::Clone => Some(Self::Sculpt),
            _ => None,
        }
    }

    pub fn of_kind(kind: BrushKind) -> Option<Self> {
        match kind {
            BrushKind::Draw => Some(Self::Drawing),
            BrushKind::Blend | BrushKind::Liquify | BrushKind::Retouch => Some(Self::Sculpt),
            BrushKind::Erase => None,
        }
    }

    pub fn tools(self) -> &'static [Tool] {
        match self {
            Self::Drawing => &[Tool::Pen, Tool::Pencil, Tool::Brush, Tool::Airbrush],
            Self::Sculpt => &[Tool::Blend, Tool::Liquify, Tool::Clone],
        }
    }

    pub fn default_tool(self) -> Tool {
        match self {
            Self::Drawing => Tool::Brush,
            Self::Sculpt => Tool::Blend,
        }
    }

    pub fn default_builtins(self) -> &'static [ToolGroup] {
        match self {
            Self::Drawing => &[
                ToolGroup::Pen,
                ToolGroup::Pencil,
                ToolGroup::Pastel,
                ToolGroup::Watercolor,
                ToolGroup::Paint,
                ToolGroup::Oil,
                ToolGroup::Airbrush,
            ],
            Self::Sculpt => &[
                ToolGroup::Blend,
                ToolGroup::WetPaint,
                ToolGroup::Effects,
                ToolGroup::Liquify,
                ToolGroup::Retouch,
            ],
        }
    }

    pub fn default_set(self) -> SetKey {
        SetKey::Builtin(self.default_builtins()[0])
    }

    pub fn title(self, l: &Localizer) -> Arc<str> {
        l.text(match self {
            Self::Drawing => MessageId::WORKSPACE_PANEL_BRUSH_SETS,
            Self::Sculpt => MessageId::COMMAND_SCULPT,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushKind { Draw, Erase, Blend, Liquify, Retouch }

impl BrushKind {
    pub fn of_tool(tool: Tool) -> Self {
        match tool {
            Tool::Pen | Tool::Pencil | Tool::Brush | Tool::Airbrush => Self::Draw,
            Tool::Eraser => Self::Erase,
            Tool::Blend => Self::Blend,
            Tool::Liquify => Self::Liquify,
            Tool::Clone | Tool::Heal | Tool::SpotHeal => Self::Retouch,
        }
    }
    pub fn of_group(group: ToolGroup) -> Self { Self::of_tool(group.tool()) }
    pub fn of_preset(base_id: u32) -> Option<Self> { tools::preset(base_id).ok().map(|p| Self::of_tool(tools::tool(p as u32))) }
    pub fn label(self, l: &Localizer) -> Arc<str> {
        l.text(match self {
            Self::Draw => MessageId::TOOL_GROUP_DRAWING,
            Self::Erase => MessageId::TOOL_GROUP_ERASER,
            Self::Blend => MessageId::TOOL_GROUP_BLEND,
            Self::Liquify => MessageId::TOOL_GROUP_LIQUIFY,
            Self::Retouch => MessageId::TOOL_GROUP_RETOUCH,
        })
    }
}

pub fn library_tool(tool: Tool) -> Tool {
    match tool { Tool::Heal | Tool::SpotHeal => Tool::Clone, other => other }
}

pub fn library_tool_label(tool: Tool, l: &Localizer) -> Arc<str> {
    match library_tool(tool) {
        Tool::Clone => ToolGroup::Retouch.localized_label(l),
        other => other.command().localized_label(l),
    }
}

pub fn library_tool_icon(tool: Tool) -> &'static str {
    match library_tool(tool) {
        Tool::Pen => ToolGroup::Pen.icon(),
        Tool::Pencil => ToolGroup::Pencil.icon(),
        Tool::Brush => ToolGroup::Paint.icon(),
        Tool::Airbrush => ToolGroup::Airbrush.icon(),
        Tool::Eraser => ToolGroup::Eraser.icon(),
        Tool::Blend => ToolGroup::Blend.icon(),
        Tool::Liquify => ToolGroup::Liquify.icon(),
        Tool::Clone | Tool::Heal | Tool::SpotHeal => ToolGroup::Retouch.icon(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SetKey { Builtin(ToolGroup), Own(u32) }

impl SetKey {
    pub fn is_own(self) -> bool { matches!(self, Self::Own(_)) }
    pub fn is_valid_id(self) -> bool {
        match self { Self::Builtin(_) => true, Self::Own(id) => (OWN_SET_FIRST..u32::MAX).contains(&id) }
    }
    pub fn key_string(self) -> String { self.to_string() }
}

impl fmt::Display for SetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Builtin(group) => {
                let raw = serde_json::to_value(group).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
                write!(f, "builtin:{raw}")
            }
            Self::Own(id) => write!(f, "own:{id}"),
        }
    }
}

impl FromStr for SetKey {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if let Some(name) = value.strip_prefix("builtin:") {
            serde_json::from_value::<ToolGroup>(serde_json::Value::String(name.into()))
                .map(Self::Builtin).map_err(|_| "Invalid built-in set key")
        } else if let Some(rest) = value.strip_prefix("own:") {
            let id: u32 = rest.parse().map_err(|_| "Invalid own set key")?;
            (OWN_SET_FIRST..u32::MAX).contains(&id).then_some(Self::Own(id)).ok_or("Invalid own set key")
        } else {
            Err("Invalid set key")
        }
    }
}

impl Serialize for SetKey {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> { serializer.collect_str(self) }
}

impl<'de> Deserialize<'de> for SetKey {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnSet {
    pub id: u32,
    pub tool: Tool,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub origin: Option<ToolGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub uid: Option<PortableId>,
    #[serde(default, deserialize_with = "crate::lenient::or_default", skip_serializing_if = "crate::tools::is_zero")]
    pub generation: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrushMeta {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub maker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub pack: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub original_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub source_file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::lenient::or_default")]
    pub source_uid: Option<PortableId>,
}

impl BrushMeta {
    pub fn is_empty(&self) -> bool {
        self.maker.is_none() && self.pack.is_none() && self.original_name.is_none()
            && self.source_file.is_none() && self.source_uid.is_none()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushPreviewSize { #[default] Compact, Large }

impl BrushPreviewSize {
    pub fn is_default(&self) -> bool { *self == Self::Compact }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryPage { Library, #[default] Brush }

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LibrarySource { Set { tool: Tool, set: SetKey }, Recent, Search { query: String } }

impl Default for LibrarySource {
    fn default() -> Self { Self::Set { tool: Tool::Pen, set: SetKey::Builtin(ToolGroup::Pen) } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum DeleteSetMode { DeleteOwnReturnBuiltins, MoveTo { destination: SetKey } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrushSwipeTone { Standard, Destructive }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushSwipeAction {
    pub id: &'static str,
    pub label: Arc<str>,
    pub icon: &'static str,
    pub tone: BrushSwipeTone,
    pub enabled: bool,
    pub action: UiAction,
}

fn swipe_action(id: &'static str, label: Arc<str>, icon: &'static str, tone: BrushSwipeTone, action: UiAction) -> BrushSwipeAction {
    BrushSwipeAction { id, label, icon, tone, enabled: true, action }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BrushSwipePolicy(crate::LayerSwipePolicy);

impl BrushSwipePolicy {
    pub fn new(action_count: usize, can_reveal: bool, row_width: f32) -> Self {
        Self(crate::LayerSwipePolicy::new(action_count, can_reveal, false, row_width))
    }
    pub fn new_with_select(action_count: usize, can_reveal: bool, can_select: bool, row_width: f32) -> Self {
        Self(crate::LayerSwipePolicy::new(action_count, can_reveal, can_select, row_width))
    }
    pub fn for_actions(actions: &[BrushSwipeAction], row_width: f32) -> Self {
        Self::new(actions.len(), actions.iter().any(|a| a.enabled), row_width)
    }
    pub fn for_brush_actions(actions: &[BrushSwipeAction], can_select: bool, row_width: f32) -> Self {
        Self::new_with_select(actions.len(), actions.iter().any(|a| a.enabled), can_select, row_width)
    }
    pub fn reveal_width(self) -> f32 { self.0.reveal_width() }
    pub fn can_reveal(self) -> bool { self.0.can_reveal() }
    pub fn can_swipe_right(self, origin: f32) -> bool { self.0.can_swipe_right(origin) }
    pub fn offset(self, origin: f32, dx: f32) -> f32 { self.0.offset(origin, dx) }
    pub fn release(self, origin: f32, offset: f32, released: bool) -> f32 { self.0.release(origin, offset, released).0 }
    pub fn release_with_select(self, origin: f32, offset: f32, released: bool) -> (f32, bool) { self.0.release(origin, offset, released) }
    pub fn brush_actions(id: u32, own: bool, hidden: bool, share_preferred: bool, l: &Localizer) -> Vec<BrushSwipeAction> {
        let menu = |action| UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action } };
        let lib = |action| UiAction::BrushLibrary { action };
        let share = swipe_action(
            if share_preferred { "share" } else { "export" },
            l.text(if share_preferred { MessageId::BRUSH_LIBRARY_SHARE_ACTION } else { MessageId::BRUSH_LIBRARY_EXPORT_ACTION }),
            if share_preferred { "layer-share-symbolic" } else { "layer-export-document-symbolic" },
            BrushSwipeTone::Standard,
            lib(BrushLibraryAction::RequestExport { target: crate::brush_pack::BrushExportTarget::Brush { id } }),
        );
        let dup = swipe_action("duplicate", l.text(MessageId::BRUSH_MENU_DUPLICATE), "edit-copy-symbolic", BrushSwipeTone::Standard, menu(crate::brush_settings::BrushMenuAction::Duplicate));
        let last = if own {
            swipe_action("delete", l.text(MessageId::BRUSH_MENU_DELETE), "user-trash-symbolic", BrushSwipeTone::Destructive, menu(crate::brush_settings::BrushMenuAction::Delete))
        } else if hidden {
            swipe_action("show", l.text(MessageId::BRUSH_LIBRARY_SHOW_AGAIN), "layer-visible-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::ShowBrush { id }))
        } else {
            swipe_action("hide", l.text(MessageId::BRUSH_LIBRARY_HIDE), "layer-hidden-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::HideBrushes { ids: vec![id] }))
        };
        vec![share, dup, last]
    }
    pub fn recent_brush_actions(id: u32, pinned: bool, l: &Localizer) -> Vec<BrushSwipeAction> {
        let lib = |action| UiAction::BrushLibrary { action };
        let pin = if pinned {
            swipe_action("unpin", l.text(MessageId::BRUSH_LIBRARY_UNPIN_SHORT), "layer-pin-outline-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::UnpinBrush { id }))
        } else {
            swipe_action("pin", l.text(MessageId::BRUSH_LIBRARY_PIN_SHORT), "layer-pin-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::PinBrush { id }))
        };
        let show = swipe_action("show", l.text(MessageId::BRUSH_LIBRARY_SHOW_SHORT), "layer-folder-open-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::ShowInLibrary { id }));
        let clear = swipe_action("clear", l.text(MessageId::BRUSH_LIBRARY_CLEAR_RECENT), "layer-clear-symbolic", BrushSwipeTone::Destructive, lib(BrushLibraryAction::ClearRecent { id }));
        vec![pin, show, clear]
    }
    pub fn set_actions(set: SetKey, hidden: bool, l: &Localizer) -> Vec<BrushSwipeAction> {
        let lib = |action| UiAction::BrushLibrary { action };
        let dup = swipe_action("duplicate", l.text(MessageId::BRUSH_MENU_DUPLICATE), "edit-copy-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::DuplicateSet { set }));
        let second = if set.is_own() {
            swipe_action("delete", l.text(MessageId::BRUSH_MENU_DELETE), "user-trash-symbolic", BrushSwipeTone::Destructive, lib(BrushLibraryAction::PromptDeleteSet { set }))
        } else if hidden {
            swipe_action("show", l.text(MessageId::BRUSH_LIBRARY_SHOW_AGAIN), "layer-visible-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::ShowSet { set }))
        } else {
            swipe_action("hide", l.text(MessageId::BRUSH_LIBRARY_HIDE), "layer-hidden-symbolic", BrushSwipeTone::Standard, lib(BrushLibraryAction::HideSet { set }))
        };
        vec![dup, second]
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BrushLibraryAction {
    OpenLibrary,
    OpenBrush { id: u32 },
    BackToLibrary,
    KeepOpen,
    NewBrushFromCurrent,
    ClearRecent { id: u32 },
    EnterSelectWith { id: u32 },
    BrowseTool { tool: Tool },
    SelectSet { set: SetKey },
    SelectRecent,
    SetSearch { query: String },
    SetPreviewSize { size: BrushPreviewSize },
    ToggleShowHidden,
    SetSelectMode { active: bool },
    SelectRows { ids: Vec<u32> },
    ToggleRowSelection { id: u32 },
    BeginRenameSet { set: SetKey },
    CancelRenameSet,
    NewSet { tool: Tool },
    RenameSet { set: SetKey, name: String },
    DuplicateSet { set: SetKey },
    DeleteSet { set: SetKey, mode: DeleteSetMode, #[serde(default)] expected_generation: Option<u64> },
    MoveSet { set: SetKey, tool: Tool },
    ReorderSet { set: SetKey, to_index: usize },
    StepSet { set: SetKey, delta: i32 },
    HideSet { set: SetKey },
    ShowSet { set: SetKey },
    MoveBrushes { ids: Arc<[u32]>, destination: SetKey, index: Option<usize> },
    CopyBrushes { ids: Arc<[u32]>, destination: SetKey, index: Option<usize> },
    ReorderBrush { id: u32, set: SetKey, to_index: usize },
    StepBrushes { ids: Vec<u32>, set: SetKey, delta: i32 },
    HideBrushes { ids: Vec<u32> },
    ShowBrush { id: u32 },
    PinBrush { id: u32 },
    UnpinBrush { id: u32 },
    RestoreBuiltinLayout,
    AddSetTile { set: SetKey },
    RemoveSetTile { set: SetKey },
    DeleteBrushes { ids: Vec<u32> },
    ShowInLibrary { id: u32 },
    PromptDeleteSet { set: SetKey },
    SetDeleteSetDestination { destination: Option<SetKey> },
    OpenAddBrushes { set: SetKey },
    UpdateAddBrushesQuery { query: String },
    ToggleAddBrushesCandidate { id: u32 },
    ConfirmAddBrushes { destination: SetKey, ids: Arc<[u32]> },
    PromptRestoreLayout,
    CloseSheet,
    RequestImport { destination: Option<SetKey> },
    RequestExport { target: crate::brush_pack::BrushExportTarget },
    PromptExportAbr { target: crate::brush_pack::BrushExportTarget },
    ConfirmExportAbr { target: crate::brush_pack::BrushExportTarget },
    OpenAboutBrush { id: u32 },
    ToggleImportBrush { file_index: usize, uid: PortableId },
    SetImportFileAll { file_index: usize, selected: bool },
    SetImportDestination { file_index: usize, destination: crate::brush_pack::ImportFileDestination },
    ConfirmImportSheet,
    CommitImportPack { files: Vec<crate::brush_pack::ImportPackFilePlan> },
    SetRestoreBackupMode { mode: crate::brush_pack::RestoreBackupMode },
    ConfirmRestoreBackupSheet,
    CommitRestoreBackup { manifest: Box<crate::brush_pack::BrushArchiveManifest>, mode: crate::brush_pack::RestoreBackupMode },
    ToggleRestoreTile { set: SetKey },
    ConfirmRestoreTiles { changes: Vec<(SetKey, bool)> },
}

impl BrushLibraryAction {
    pub(crate) fn into_op(self) -> Result<BrushLibraryOp, Self> {
        Ok(match self {
            Self::NewSet { tool } => BrushLibraryOp::NewSet { tool },
            Self::RenameSet { set, name } => BrushLibraryOp::RenameSet { set, name },
            Self::DuplicateSet { set } => BrushLibraryOp::DuplicateSet { set },
            Self::DeleteSet { set, mode, expected_generation } => BrushLibraryOp::DeleteSet { set, mode, expected_generation },
            Self::MoveSet { set, tool } => BrushLibraryOp::MoveSet { set, tool },
            Self::ReorderSet { set, to_index } => BrushLibraryOp::ReorderSet { set, to_index, family: None, include_hidden: true },
            Self::StepSet { set, delta } => BrushLibraryOp::StepSet { set, delta, family: None, include_hidden: true },
            Self::HideSet { set } => BrushLibraryOp::SetHiddenSet { set, hidden: true },
            Self::ShowSet { set } => BrushLibraryOp::SetHiddenSet { set, hidden: false },
            Self::MoveBrushes { ids, destination, index } => BrushLibraryOp::MoveBrushes { ids: ids.to_vec(), destination, index },
            Self::CopyBrushes { ids, destination, index } => BrushLibraryOp::CopyBrushes { ids: ids.to_vec(), destination, index },
            Self::ConfirmAddBrushes { destination, ids } => BrushLibraryOp::CopyBrushes { ids: ids.to_vec(), destination, index: None },
            Self::ReorderBrush { id, set, to_index } => BrushLibraryOp::ReorderBrush { id, set, to_index },
            Self::StepBrushes { ids, set, delta } => BrushLibraryOp::StepBrushes { ids, set, delta },
            Self::HideBrushes { ids } => BrushLibraryOp::SetHiddenBrushes { ids, hidden: true },
            Self::ShowBrush { id } => BrushLibraryOp::SetHiddenBrushes { ids: vec![id], hidden: false },
            Self::PinBrush { id } => BrushLibraryOp::SetPin { id, pinned: true },
            Self::UnpinBrush { id } => BrushLibraryOp::SetPin { id, pinned: false },
            Self::RestoreBuiltinLayout => BrushLibraryOp::RestoreBuiltinLayout,
            Self::DeleteBrushes { ids } => BrushLibraryOp::DeleteBrushes { ids },
            Self::CommitImportPack { files } => BrushLibraryOp::ImportPack { files },
            Self::CommitRestoreBackup { manifest, mode } => BrushLibraryOp::RestoreBackup { manifest, mode },
            other => return Err(other),
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedLibrary {
    pub family_sets: BTreeMap<BrushSetFamily, Vec<SetKey>>,
    pub tool_sets: BTreeMap<Tool, Vec<SetKey>>,
    pub set_tool: BTreeMap<SetKey, Tool>,
    pub set_brushes: BTreeMap<SetKey, Vec<u32>>,
    pub brush_set: BTreeMap<u32, SetKey>,
    pub hidden_sets: BTreeSet<SetKey>,
    pub hidden_brushes: BTreeSet<u32>,
    pub custom_layouts: BTreeSet<Tool>,
}

impl ResolvedLibrary {
    fn place_set(&mut self, placed: &mut BTreeSet<SetKey>, tool: Tool, key: SetKey) {
        if placed.insert(key) {
            self.tool_sets.entry(tool).or_default().push(key);
            self.set_tool.insert(key, tool);
            self.set_brushes.entry(key).or_default();
        }
    }

    pub fn of(memory: &ToolMemory) -> Self {
        let mut resolved = Self::default();
        let mut set_home: BTreeMap<SetKey, BrushKind> = BTreeMap::new();
        let mut builtins: BTreeMap<Tool, Vec<SetKey>> = BTreeMap::new();
        for group in ToolGroup::ALL {
            let tool = library_tool(group.tool());
            let key = SetKey::Builtin(group);
            builtins.entry(tool).or_default().push(key);
            set_home.insert(key, BrushKind::of_tool(tool));
        }
        let mut owns: BTreeMap<Tool, Vec<SetKey>> = BTreeMap::new();
        for (&id, set) in &memory.sets {
            if (OWN_SET_FIRST..u32::MAX).contains(&id) {
                let tool = library_tool(set.tool);
                let key = SetKey::Own(id);
                owns.entry(tool).or_default().push(key);
                set_home.insert(key, BrushKind::of_tool(tool));
            }
        }
        let mut placed = BTreeSet::new();
        for tool in LIBRARY_TOOLS {
            let kind = BrushKind::of_tool(tool);
            resolved.tool_sets.entry(tool).or_default();
            if let Some(layout) = memory.layouts.get(&tool) {
                resolved.custom_layouts.insert(tool);
                for &key in layout {
                    if set_home.get(&key) == Some(&kind) { resolved.place_set(&mut placed, tool, key); }
                }
            }
        }
        for tool in LIBRARY_TOOLS {
            for &key in builtins.get(&tool).into_iter().flatten().chain(owns.get(&tool).into_iter().flatten()) {
                resolved.place_set(&mut placed, tool, key);
            }
        }
        for family in BrushSetFamily::ALL {
            let has_legacy = family.tools().iter().any(|tool| memory.layouts.contains_key(tool));
            let seeded: Vec<SetKey> = if has_legacy {
                family.tools().iter().flat_map(|t| resolved.tool_sets.get(t).into_iter().flatten().copied()).collect()
            } else {
                let mut list: Vec<SetKey> = family.default_builtins().iter().copied().map(SetKey::Builtin).collect();
                for &tool in family.tools() {
                    for &key in resolved.tool_sets.get(&tool).into_iter().flatten() {
                        if !list.contains(&key) { list.push(key); }
                    }
                }
                list
            };
            let order = if let Some(saved) = memory.family_layouts.get(&family) {
                for &tool in family.tools() {
                    resolved.custom_layouts.insert(tool);
                }
                let mut seen = BTreeSet::new();
                let mut out = Vec::with_capacity(seeded.len());
                for &key in saved {
                    if resolved.set_tool.get(&key).and_then(|&t| BrushSetFamily::of_tool(t)) == Some(family) && seen.insert(key) {
                        out.push(key);
                    }
                }
                for key in seeded {
                    if seen.insert(key) { out.push(key); }
                }
                out
            } else {
                seeded
            };
            for &tool in family.tools() {
                let filtered: Vec<SetKey> = order.iter().copied().filter(|key| resolved.set_tool.get(key) == Some(&tool)).collect();
                resolved.tool_sets.insert(tool, filtered);
            }
            resolved.family_sets.insert(family, order);
        }
        let mut assigned = BTreeSet::new();
        let all_sets: Vec<SetKey> = LIBRARY_TOOLS.iter().flat_map(|t| resolved.sets_of(*t).iter().copied()).collect();
        for set in all_sets {
            let (Some(custom), Some(&tool)) = (memory.members.get(&set), resolved.set_tool.get(&set)) else { continue };
            let kind = BrushKind::of_tool(tool);
            let list = resolved.set_brushes.entry(set).or_default();
            for &brush_id in custom {
                if memory.exists(brush_id) && BrushKind::of_preset(memory.base_id(brush_id)) == Some(kind) && assigned.insert(brush_id) {
                    list.push(brush_id);
                    resolved.brush_set.insert(brush_id, set);
                }
            }
        }
        for brush_id in tools::brush_ids() {
            let home = SetKey::Builtin(tools::group(brush_id));
            if resolved.set_tool.contains_key(&home) && assigned.insert(brush_id) {
                resolved.set_brushes.entry(home).or_default().push(brush_id);
                resolved.brush_set.insert(brush_id, home);
            }
        }
        for (&brush_id, own) in &memory.brushes {
            if brush_id < OWN_BRUSH_FIRST || assigned.contains(&brush_id) { continue; }
            let Ok(base) = tools::preset(own.base) else { continue };
            let base_id = base as u32;
            let kind = BrushKind::of_tool(tools::tool(base_id));
            let home = SetKey::Builtin(tools::group(base_id));
            let target = own.original.and_then(|o| resolved.brush_set.get(&o).copied())
                .filter(|&s| resolved.set_tool.get(&s).is_some_and(|&t| BrushKind::of_tool(t) == kind))
                .unwrap_or(home);
            let list = resolved.set_brushes.entry(target).or_default();
            let pos = own.original.and_then(|o| list.iter().position(|&id| id == o)).map_or(list.len(), |i| i + 1);
            list.insert(pos, brush_id);
            assigned.insert(brush_id);
            resolved.brush_set.insert(brush_id, target);
        }
        resolved.hidden_sets = memory.hidden_sets.iter().copied().filter(|s| resolved.set_tool.contains_key(s)).collect();
        resolved.hidden_brushes = memory.hidden_brushes.iter().copied().filter(|id| assigned.contains(id)).collect();
        resolved
    }

    pub fn sets_of(&self, tool: Tool) -> &[SetKey] { self.tool_sets.get(&library_tool(tool)).map_or(&[], Vec::as_slice) }
    pub fn sets_of_family(&self, family: BrushSetFamily) -> &[SetKey] { self.family_sets.get(&family).map_or(&[], Vec::as_slice) }
    pub fn family_of_set(&self, set: SetKey) -> Option<BrushSetFamily> { self.tool_of_set(set).and_then(BrushSetFamily::of_tool) }
    pub fn visible_sets_of(&self, tool: Tool, include_hidden: bool) -> Vec<SetKey> {
        self.sets_of(tool).iter().copied().filter(|s| include_hidden || !self.hidden_sets.contains(s)).collect()
    }
    pub fn visible_sets_of_family(&self, family: BrushSetFamily, include_hidden: bool) -> Vec<SetKey> {
        self.sets_of_family(family).iter().copied().filter(|s| include_hidden || !self.hidden_sets.contains(s)).collect()
    }
    pub fn brushes_of(&self, set: SetKey) -> &[u32] { self.set_brushes.get(&set).map_or(&[], Vec::as_slice) }
    pub fn visible_brushes_of(&self, set: SetKey, include_hidden: bool) -> Vec<u32> {
        self.brushes_of(set).iter().copied().filter(|id| include_hidden || !self.hidden_brushes.contains(id)).collect()
    }
    pub fn set_of(&self, brush_id: u32) -> Option<SetKey> { self.brush_set.get(&brush_id).copied() }
    pub fn tool_of_set(&self, set: SetKey) -> Option<Tool> { self.set_tool.get(&set).copied() }
    pub fn resolved_tool_of(&self, brush_id: u32) -> Option<Tool> { self.set_of(brush_id).and_then(|s| self.tool_of_set(s)) }
    pub fn is_set_hidden(&self, set: SetKey) -> bool { self.hidden_sets.contains(&set) }
    pub fn is_brush_directly_hidden(&self, brush_id: u32) -> bool { self.hidden_brushes.contains(&brush_id) }
    pub fn is_brush_hidden(&self, brush_id: u32) -> bool {
        self.hidden_brushes.contains(&brush_id) || self.set_of(brush_id).is_some_and(|s| self.hidden_sets.contains(&s))
    }
    pub fn first_visible_brush_in_set(&self, set: SetKey) -> Option<u32> {
        (!self.hidden_sets.contains(&set)).then(|| self.brushes_of(set).iter().copied().find(|id| !self.hidden_brushes.contains(id))).flatten()
    }
    pub fn first_visible_set_of(&self, tool: Tool) -> Option<SetKey> {
        let visible = self.visible_sets_of(tool, false);
        visible.iter().copied().find(|&s| self.first_visible_brush_in_set(s).is_some()).or_else(|| visible.first().copied())
    }
    pub fn first_visible_set_of_family(&self, family: BrushSetFamily) -> Option<SetKey> {
        let visible = self.visible_sets_of_family(family, false);
        visible.iter().copied().find(|&s| self.first_visible_brush_in_set(s).is_some()).or_else(|| visible.first().copied())
    }
    pub fn recent_brushes(&self, memory: &ToolMemory) -> Vec<(u32, bool)> {
        self.recent_brushes_in(memory, None)
    }
    pub fn recent_brushes_in(&self, memory: &ToolMemory, family: Option<BrushSetFamily>) -> Vec<(u32, bool)> {
        let matches_family = |id: u32| family.is_none_or(|f| self.set_of(id).and_then(|s| self.family_of_set(s)) == Some(f));
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in &memory.pins {
            if self.brush_set.contains_key(&id) && !self.is_brush_hidden(id) && matches_family(id) && seen.insert(id) { out.push((id, true)); }
        }
        let mut unpinned = 0usize;
        for &id in &memory.recent {
            if unpinned >= MAX_RECENT_BRUSHES { break; }
            if self.brush_set.contains_key(&id) && !self.is_brush_hidden(id) && matches_family(id) && seen.insert(id) {
                out.push((id, false));
                unpinned += 1;
            }
        }
        out
    }
    pub fn set_label(&self, memory: &ToolMemory, set: SetKey, l: &Localizer) -> Arc<str> {
        match set {
            SetKey::Builtin(group) => group.localized_label(l),
            SetKey::Own(id) => memory.sets.get(&id).map_or_else(|| Arc::from(""), |s| Arc::from(s.name.as_str())),
        }
    }
    pub fn set_icon(&self, memory: &ToolMemory, set: SetKey) -> &'static str {
        match set {
            SetKey::Builtin(group) => group.icon(),
            SetKey::Own(id) => memory.sets.get(&id).map_or("paint", |s| s.origin.map_or_else(|| library_tool_icon(s.tool), ToolGroup::icon)),
        }
    }
    pub fn check_brushes_destination(
        &self,
        memory: &ToolMemory,
        ids: &[u32],
        destination: SetKey,
        check_names: bool,
        l: &Localizer,
    ) -> Result<(), String> {
        let dest_tool = self.tool_of_set(destination).ok_or("Unknown brush set")?;
        let dest_kind = BrushKind::of_tool(dest_tool);
        if ids.is_empty() { return Err("Choose at least one brush".into()); }
        let mut bad = 0usize;
        for &id in ids {
            if !self.brush_set.contains_key(&id) { return Err("Unknown brush".into()); }
            let kind = BrushKind::of_preset(memory.base_id(id)).ok_or("Unknown brush")?;
            if kind != dest_kind { bad += 1; }
        }
        if bad > 0 {
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("tool", library_tool_label(dest_tool, l).to_string());
            return if ids.len() == 1 {
                args.set("kind", dest_kind.label(l).to_string());
                Err(l.format(MessageId::BRUSH_LIBRARY_KIND_MISMATCH_ONE, &args))
            } else {
                args.set("bad", bad);
                args.set("total", ids.len());
                Err(l.format(MessageId::BRUSH_LIBRARY_KIND_MISMATCH_MANY, &args))
            };
        }
        if check_names {
            let moving: HashSet<u32> = ids.iter().copied().collect();
            let mut taken: HashSet<String> = self.brushes_of(destination).iter().copied()
                .filter(|other| !moving.contains(other))
                .filter_map(|other| memory.label(other, l))
                .map(|s| s.trim().to_lowercase()).collect();
            let taken_msg = format_group_msg(l, MessageId::BRUSH_SETTINGS_NAME_TAKEN, &self.set_label(memory, destination, l));
            for &id in ids {
                let label = memory.label(id, l).ok_or("Unknown brush")?.trim().to_lowercase();
                if !taken.insert(label) { return Err(taken_msg); }
            }
        }
        Ok(())
    }
    pub fn check_set_destination(&self, memory: &ToolMemory, set: SetKey, target_tool: Tool, l: &Localizer) -> Result<(), String> {
        let source_tool = self.tool_of_set(set).ok_or("Unknown brush set")?;
        let target_tool = library_tool(target_tool);
        if BrushKind::of_tool(source_tool) != BrushKind::of_tool(target_tool) {
            let mut args = fluent_bundle::FluentArgs::new();
            args.set("kind", BrushKind::of_tool(target_tool).label(l).to_string());
            args.set("tool", library_tool_label(target_tool, l).to_string());
            return Err(l.format(MessageId::BRUSH_LIBRARY_KIND_MISMATCH_ONE, &args));
        }
        if source_tool != target_tool
            && let Some(err) = self.set_name_check(memory, Some(set), target_tool, l).error(self.set_label(memory, set, l).trim())
        {
            return Err(err.to_owned());
        }
        Ok(())
    }
    pub fn brush_name_check(&self, memory: &ToolMemory, exclude_id: Option<u32>, set: SetKey, l: &Localizer) -> crate::BrushNameCheck {
        let taken = self.brushes_of(set).iter().copied()
            .filter(|&o| Some(o) != exclude_id)
            .filter_map(|o| memory.label(o, l)).map(|s| s.to_lowercase()).collect();
        name_check(taken, &self.set_label(memory, set, l), l)
    }
    pub fn set_name_check(&self, memory: &ToolMemory, exclude_set: Option<SetKey>, tool: Tool, l: &Localizer) -> crate::BrushNameCheck {
        let tool = library_tool(tool);
        let taken = self.sets_of(tool).iter().copied()
            .filter(|&o| Some(o) != exclude_set)
            .map(|o| self.set_label(memory, o, l).to_lowercase()).collect();
        name_check(taken, &library_tool_label(tool, l), l)
    }
}

fn format_group_msg(l: &Localizer, id: MessageId, group: &str) -> String {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("group", group);
    l.format(id, &args)
}

fn format_name_msg(l: &Localizer, id: MessageId, name: &str) -> String {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("name", name);
    l.format(id, &args)
}

fn format_batch_step(tools: &ToolMemory, ids: &[u32], one: MessageId, many: MessageId, l: &Localizer) -> String {
    if ids.len() == 1 && let Some(name) = tools.label(ids[0], l) {
        format_name_msg(l, one, &name)
    } else {
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("count", ids.len());
        l.format(many, &args)
    }
}

fn name_check(taken: Vec<String>, group: &str, l: &Localizer) -> crate::BrushNameCheck {
    crate::BrushNameCheck {
        limit: SET_NAME_LIMIT,
        taken,
        missing: l.text(MessageId::BRUSH_SETTINGS_NAME_MISSING),
        too_long: l.text(MessageId::BRUSH_SETTINGS_NAME_LONG),
        taken_message: Arc::from(format_group_msg(l, MessageId::BRUSH_SETTINGS_NAME_TAKEN, group)),
    }
}

pub type MapDelta<K, V> = BTreeMap<K, (Option<V>, Option<V>)>;

fn diff_filtered_map<K: Ord + Clone, V: PartialEq + Clone>(
    before: &BTreeMap<K, V>,
    after: &BTreeMap<K, V>,
    keep: impl Fn(&K) -> bool,
) -> MapDelta<K, V> {
    let mut out = BTreeMap::new();
    for k in before.keys().chain(after.keys()) {
        if keep(k) && !out.contains_key(k) && before.get(k) != after.get(k) {
            out.insert(k.clone(), (before.get(k).cloned(), after.get(k).cloned()));
        }
    }
    out
}

fn diff_map<K: Ord + Clone, V: PartialEq + Clone>(before: &BTreeMap<K, V>, after: &BTreeMap<K, V>) -> MapDelta<K, V> {
    diff_filtered_map(before, after, |_| true)
}

fn diff_set<K: Ord + Copy>(before: &BTreeSet<K>, after: &BTreeSet<K>) -> BTreeMap<K, (bool, bool)> {
    before.symmetric_difference(after).map(|&k| (k, (before.contains(&k), after.contains(&k)))).collect()
}

fn check_map<K: Ord, V: PartialEq>(current: &BTreeMap<K, V>, delta: &MapDelta<K, V>, redo: bool) -> bool {
    delta.iter().all(|(k, (b, a))| current.get(k) == (if redo { b } else { a }).as_ref())
}

fn apply_map<K: Ord + Clone, V: Clone>(current: &mut BTreeMap<K, V>, delta: &MapDelta<K, V>, redo: bool) {
    for (k, (b, a)) in delta {
        match if redo { a } else { b } {
            Some(v) => { current.insert(k.clone(), v.clone()); }
            None => { current.remove(k); }
        }
    }
}

fn merge_map_delta<K: Ord + Clone, V: PartialEq>(base: &mut MapDelta<K, V>, next: MapDelta<K, V>) {
    for (k, (nb, na)) in next {
        match base.entry(k) {
            std::collections::btree_map::Entry::Occupied(mut e) => {
                if e.get().0 == na { e.remove(); } else { e.get_mut().1 = na; }
            }
            std::collections::btree_map::Entry::Vacant(e) => if nb != na { e.insert((nb, na)); },
        }
    }
}

fn merge_opt_delta<V: PartialEq>(base: &mut Option<(Option<V>, Option<V>)>, next: Option<(Option<V>, Option<V>)>) {
    let Some((nb, na)) = next else { return };
    match base {
        Some((ob, oa)) => if *ob == na { *base = None; } else { *oa = na; },
        None => if nb != na { *base = Some((nb, na)); },
    }
}

fn diff_opt_field<V: PartialEq + Clone>(before: &Option<V>, after: &Option<V>) -> Option<(Option<V>, Option<V>)> {
    (before != after).then(|| (before.clone(), after.clone()))
}

fn check_nested_map<K: Ord, V: PartialEq>(current: Option<&BTreeMap<K, V>>, delta: &MapDelta<K, V>, redo: bool) -> bool {
    delta.iter().all(|(k, (b, a))| current.and_then(|m| m.get(k)) == (if redo { b } else { a }).as_ref())
}

fn apply_nested_map<K: Ord + Clone, V: Clone>(outer: &mut BTreeMap<u32, BTreeMap<K, V>>, id: u32, delta: &MapDelta<K, V>, redo: bool) {
    if delta.is_empty() { return; }
    let inner = outer.entry(id).or_default();
    apply_map(inner, delta, redo);
    if inner.is_empty() { outer.remove(&id); }
}

fn apply_opt_map<V: Clone>(outer: &mut BTreeMap<u32, V>, id: u32, delta: &Option<(Option<V>, Option<V>)>, redo: bool) {
    if let Some((b, a)) = delta {
        match if redo { a } else { b } {
            Some(v) => { outer.insert(id, v.clone()); }
            None => { outer.remove(&id); }
        }
    }
}

fn step_generation(current: &mut u64, before: u64, after: u64, redo: bool) {
    if !redo && *current == after {
        *current = before;
    } else if redo && *current == before {
        *current = after;
    } else {
        *current = current.wrapping_add(1);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushFieldChanges {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: MapDelta<String, f32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: MapDelta<String, layer_core::color::RgbColor>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub curves: MapDelta<crate::BrushCurveKey, crate::CurveChoice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tip: Option<(Option<crate::SavedBrushTip>, Option<crate::SavedBrushTip>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub second_tip: Option<(Option<crate::SavedBrushTip>, Option<crate::SavedBrushTip>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture: Option<(Option<crate::SavedBrushTexture>, Option<crate::SavedBrushTexture>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brush_type: Option<(Option<crate::BrushType>, Option<crate::BrushType>)>,
}

impl BrushFieldChanges {
    fn diff(before: &crate::brush_settings::BrushFields, after: &crate::brush_settings::BrushFields, keep_setting: impl Fn(&String) -> bool) -> Self {
        Self {
            settings: diff_filtered_map(&before.settings, &after.settings, keep_setting),
            colors: diff_map(&before.colors, &after.colors),
            curves: diff_map(&before.curves, &after.curves),
            tip: diff_opt_field(&before.tip, &after.tip),
            second_tip: diff_opt_field(&before.second_tip, &after.second_tip),
            texture: diff_opt_field(&before.texture, &after.texture),
            brush_type: diff_opt_field(&before.brush_type, &after.brush_type),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.settings.is_empty() && self.colors.is_empty() && self.curves.is_empty()
            && self.tip.is_none() && self.second_tip.is_none() && self.texture.is_none() && self.brush_type.is_none()
    }

    fn merge(&mut self, next: Self) {
        merge_map_delta(&mut self.settings, next.settings);
        merge_map_delta(&mut self.colors, next.colors);
        merge_map_delta(&mut self.curves, next.curves);
        merge_opt_delta(&mut self.tip, next.tip);
        merge_opt_delta(&mut self.second_tip, next.second_tip);
        merge_opt_delta(&mut self.texture, next.texture);
        merge_opt_delta(&mut self.brush_type, next.brush_type);
    }

    #[allow(clippy::too_many_arguments)]
    fn check(
        &self,
        settings: Option<&BTreeMap<String, f32>>,
        colors: Option<&BTreeMap<String, layer_core::color::RgbColor>>,
        curves: Option<&crate::CurveOverrides>,
        tip: Option<&crate::SavedBrushTip>,
        second_tip: Option<&crate::SavedBrushTip>,
        texture: Option<&crate::SavedBrushTexture>,
        brush_type: Option<crate::BrushType>,
        redo: bool,
    ) -> bool {
        check_nested_map(settings, &self.settings, redo)
            && check_nested_map(colors, &self.colors, redo)
            && check_nested_map(curves, &self.curves, redo)
            && self.tip.as_ref().is_none_or(|(b, a)| tip == (if redo { b } else { a }).as_ref())
            && self.second_tip.as_ref().is_none_or(|(b, a)| second_tip == (if redo { b } else { a }).as_ref())
            && self.texture.as_ref().is_none_or(|(b, a)| texture == (if redo { b } else { a }).as_ref())
            && self.brush_type.as_ref().is_none_or(|(b, a)| brush_type == *(if redo { b } else { a }))
    }

    fn apply_overrides(&self, current: &mut ToolMemory, preset: u32, redo: bool) {
        apply_nested_map(&mut current.overrides, preset, &self.settings, redo);
        apply_nested_map(&mut current.colors, preset, &self.colors, redo);
        apply_nested_map(&mut current.curves, preset, &self.curves, redo);
        apply_opt_map(&mut current.tips, preset, &self.tip, redo);
        apply_opt_map(&mut current.second_tips, preset, &self.second_tip, redo);
        apply_opt_map(&mut current.textures, preset, &self.texture, redo);
        apply_opt_map(&mut current.brush_types, preset, &self.brush_type, redo);
    }

    fn apply_own(&self, own: &mut crate::tools::OwnBrush, redo: bool) {
        apply_map(&mut own.settings, &self.settings, redo);
        apply_map(&mut own.colors, &self.colors, redo);
        apply_map(&mut own.curves, &self.curves, redo);
        if let Some((b, a)) = &self.tip { own.tip = if redo { a.clone() } else { b.clone() }; }
        if let Some((b, a)) = &self.second_tip { own.second_tip = if redo { a.clone() } else { b.clone() }; }
        if let Some((b, a)) = &self.texture { own.texture = if redo { a.clone() } else { b.clone() }; }
        if let Some((b, a)) = &self.brush_type { own.brush_type = if redo { *a } else { *b }; }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushValuesDelta {
    #[serde(default, skip_serializing_if = "BrushFieldChanges::is_empty")]
    pub overrides: BrushFieldChanges,
    #[serde(default, skip_serializing_if = "BrushFieldChanges::is_empty")]
    pub baseline: BrushFieldChanges,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<(u64, u64)>,
}

impl BrushValuesDelta {
    pub fn diff(before: &BrushValues, after: &BrushValues) -> Self {
        Self::diff_with_options(before, after, None, false)
    }

    pub fn diff_with_coalescing(before: &BrushValues, after: &BrushValues, coalescing: Option<&str>) -> Self {
        Self::diff_with_options(before, after, coalescing, false)
    }

    pub fn diff_with_options(
        before: &BrushValues,
        after: &BrushValues,
        coalescing: Option<&str>,
        include_working: bool,
    ) -> Self {
        let overrides = BrushFieldChanges::diff(&before.overrides, &after.overrides, |k| {
            include_working
                || !crate::tool_settings::is_working_setting(k)
                || coalescing == Some(k.as_str())
                || crate::tool_settings::supersedes(k)
                    .is_some_and(|prev| before.overrides.settings.contains_key(prev) != after.overrides.settings.contains_key(prev))
        });
        let baseline = before.baseline.as_ref().zip(after.baseline.as_ref())
            .map_or_default(|(b, a)| BrushFieldChanges::diff(b, a, |_| true));
        let mut delta = Self { overrides, baseline, generation: None };
        if !delta.is_empty() && let (Some(bg), Some(ag)) = (before.generation, after.generation) && bg != ag {
            delta.generation = Some((bg, ag));
        }
        delta
    }

    pub fn is_empty(&self) -> bool { self.overrides.is_empty() && self.baseline.is_empty() }

    pub fn single_coalesce_key(&self) -> Option<String> {
        if !self.baseline.is_empty() || !self.overrides.colors.is_empty()
            || self.overrides.tip.is_some() || self.overrides.second_tip.is_some() || self.overrides.texture.is_some() || self.overrides.brush_type.is_some()
        {
            return None;
        }
        let eff: Vec<_> = self.overrides.settings.keys()
            .filter(|k| !self.overrides.settings.iter().any(|(o, (_, after))| after.is_some() && crate::tool_settings::supersedes(o) == Some(k.as_str())))
            .collect();
        if eff.len() == 1 && self.overrides.curves.is_empty() {
            Some(eff[0].clone())
        } else if eff.is_empty() && self.overrides.curves.len() == 1 {
            self.overrides.curves.keys().next().map(|key| format!("curve:{}", key.as_str()))
        } else {
            None
        }
    }

    pub fn merge(&mut self, next: Self) {
        self.overrides.merge(next.overrides);
        self.baseline.merge(next.baseline);
        if let Some((nb, na)) = next.generation {
            self.generation = Some(match self.generation {
                Some((ob, _)) => (ob, na),
                None => (nb, na),
            });
        }
    }

    fn can_apply_fields(&self, current: &ToolMemory, preset: u32, redo: bool, require_exists: bool) -> bool {
        if require_exists && !current.exists(preset) { return false; }
        if !self.overrides.check(
            current.overrides.get(&preset),
            current.colors.get(&preset),
            current.curves.get(&preset),
            current.tips.get(&preset),
            current.second_tips.get(&preset),
            current.textures.get(&preset),
            current.brush_types.get(&preset).copied(),
            redo,
        ) {
            return false;
        }
        if !self.baseline.is_empty() {
            let Some(own) = current.brushes.get(&preset) else { return false };
            if !self.baseline.check(
                Some(&own.settings), Some(&own.colors), Some(&own.curves),
                own.tip.as_ref(), own.second_tip.as_ref(), own.texture.as_ref(), own.brush_type, redo,
            ) {
                return false;
            }
        }
        true
    }

    pub fn can_apply(&self, current: &ToolMemory, preset: u32, redo: bool) -> bool {
        self.can_apply_fields(current, preset, redo, true)
    }

    pub fn apply(&self, current: &mut ToolMemory, preset: u32, redo: bool) {
        if !current.exists(preset) { current.clear_brush_overrides(preset); return; }
        self.overrides.apply_overrides(current, preset, redo);
        if let Some(own) = current.brushes.get_mut(&preset) {
            if !self.baseline.is_empty() { self.baseline.apply_own(own, redo); }
            if let Some((bg, ag)) = self.generation { step_generation(&mut own.generation, bg, ag, redo); }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(deserialize = "C: Deserialize<'de>, T: Deserialize<'de>"))]
pub struct OrderSlot<C, T> {
    pub container: C,
    #[serde(default)]
    pub index: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev: Option<T>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<T>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(bound(deserialize = "C: Deserialize<'de>, T: Deserialize<'de>"))]
pub struct OrderDelta<C, T> {
    pub item: T,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<OrderSlot<C, T>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<OrderSlot<C, T>>,
}

fn scan_order_slots<'a, C: Copy + Ord, T: Copy + Eq + Ord + 'a>(
    containers: impl IntoIterator<Item = C>,
    touched: &BTreeSet<T>,
    list_of: impl Fn(C) -> &'a [T],
) -> BTreeMap<T, OrderSlot<C, T>> {
    let mut slots = BTreeMap::new();
    for c in containers {
        let list = list_of(c);
        for (index, &item) in list.iter().enumerate() {
            if touched.contains(&item) {
                slots.insert(item, OrderSlot {
                    container: c,
                    index,
                    prev: index.checked_sub(1).and_then(|k| list.get(k).copied()),
                    next: list.get(index + 1).copied(),
                });
            }
        }
    }
    slots
}

fn diff_order_touched<'a, C: Copy + Eq + Ord, T: Copy + Eq + Ord + 'a>(
    touched: &[T],
    before_container: impl Fn(T) -> Option<C>,
    after_container: impl Fn(T) -> Option<C>,
    before_list: impl Fn(C) -> &'a [T],
    after_list: impl Fn(C) -> &'a [T],
) -> Vec<OrderDelta<C, T>> {
    if touched.is_empty() { return Vec::new(); }
    let set: BTreeSet<T> = touched.iter().copied().collect();
    let bc: BTreeSet<C> = set.iter().filter_map(|&item| before_container(item)).collect();
    let ac: BTreeSet<C> = set.iter().filter_map(|&item| after_container(item)).collect();
    let before_slots = scan_order_slots(bc, &set, before_list);
    let after_slots = scan_order_slots(ac, &set, after_list);
    set.into_iter().filter_map(|item| {
        let (b, a) = (before_slots.get(&item).copied(), after_slots.get(&item).copied());
        (b != a).then_some(OrderDelta { item, before: b, after: a })
    }).collect()
}

fn check_order_deltas<'a, C: Copy + Eq, T: Copy + Eq + 'a>(
    deltas: &[OrderDelta<C, T>],
    redo: bool,
    container_of: impl Fn(T) -> Option<C>,
    list_of: impl Fn(C) -> &'a [T],
    item_live: impl Fn(T) -> bool,
    container_live: impl Fn(C) -> bool,
) -> bool {
    for delta in deltas {
        let (expected, target) = if redo { (delta.before, delta.after) } else { (delta.after, delta.before) };
        if let Some(exp) = expected {
            if container_of(delta.item) != Some(exp.container) { return false; }
            let list = list_of(exp.container);
            let Some(pos) = list.iter().position(|&e| e == delta.item) else { return false };
            if target.is_some_and(|t| t.container == exp.container) {
                if let Some(next) = exp.next && list.contains(&next) {
                    if list.get(pos + 1) != Some(&next) { return false; }
                } else if let Some(prev) = exp.prev && list.contains(&prev)
                    && (pos == 0 || list.get(pos - 1) != Some(&prev))
                {
                    return false;
                }
            }
        } else if let Some(tgt) = target && container_of(delta.item) == Some(tgt.container) {
            return false;
        }
        if let Some(tgt) = target && (!item_live(delta.item) || !container_live(tgt.container)) {
            return false;
        }
    }
    true
}

fn apply_order_deltas<C: Copy + Ord, T: Copy + Eq>(
    lists: &mut BTreeMap<C, Vec<T>>,
    deltas: &[OrderDelta<C, T>],
    redo: bool,
) {
    for delta in deltas {
        for list in lists.values_mut() { list.retain(|&e| e != delta.item); }
    }
    let mut insertions: Vec<_> = deltas.iter()
        .filter_map(|delta| (if redo { delta.after } else { delta.before }).map(|tgt| (tgt, delta.item)))
        .collect();
    insertions.sort_by_key(|(tgt, _)| (tgt.container, tgt.index));
    let mut i = 0;
    while i < insertions.len() {
        let mut end = i + 1;
        while end < insertions.len()
            && insertions[end].0.container == insertions[end - 1].0.container
            && insertions[end].0.index == insertions[end - 1].0.index + 1
        {
            end += 1;
        }
        let (first, last) = (insertions[i].0, insertions[end - 1].0);
        if let Some(list) = lists.get_mut(&first.container) {
            let pos = last.next
                .and_then(|n| list.iter().position(|&e| e == n))
                .or_else(|| first.prev.and_then(|p| list.iter().position(|&e| e == p).map(|k| k + 1)))
                .unwrap_or_else(|| if first.prev.is_none() && last.next.is_some() { 0 } else { list.len() });
            list.splice(pos..pos, insertions[i..end].iter().map(|&(_, item)| item));
        }
        i = end;
    }
}

fn same_own_brush(a: &crate::tools::OwnBrush, b: &crate::tools::OwnBrush) -> bool {
    a.base == b.base && a.name == b.name && a.settings == b.settings && a.colors == b.colors
        && a.curves == b.curves && a.tip == b.tip && a.texture == b.texture
        && a.brush_type == b.brush_type && a.meta == b.meta && a.generation == b.generation
}

fn same_own_set(a: &OwnSet, b: &OwnSet) -> bool {
    a.id == b.id && a.tool == b.tool && a.name == b.name && a.origin == b.origin && a.generation == b.generation
}

fn restore_remembered_map<K: Ord + Copy, V: PartialEq + Clone>(current: &mut BTreeMap<K, V>, delta: &MapDelta<K, V>, redo: bool) {
    for (&k, (b, a)) in delta {
        let (expected, target) = if redo { (b, a) } else { (a, b) };
        if current.get(&k) == expected.as_ref() {
            match target {
                Some(v) => { current.insert(k, v.clone()); }
                None => { current.remove(&k); }
            }
        }
    }
}

fn restore_remembered_opt(current: &mut Option<u32>, delta: Option<(Option<u32>, Option<u32>)>, redo: bool) {
    if let Some((b, a)) = delta {
        let (expected, target) = if redo { (b, a) } else { (a, b) };
        if *current == expected { *current = target; }
    }
}

macro_rules! for_strict_maps {
    ($m:ident) => {
        $m!(layouts, family_layouts, members, panel)
    };
}

mod u32_map {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::{Error, MapAccess, Visitor}};
    use std::{collections::BTreeMap, fmt, marker::PhantomData};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Key { Num(u32), Str(String) }

    pub fn serialize<S: Serializer, V: Serialize>(map: &BTreeMap<u32, V>, s: S) -> Result<S::Ok, S::Error> {
        crate::lenient::u32_map_ser(map, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, V: Deserialize<'de>>(d: D) -> Result<BTreeMap<u32, V>, D::Error> {
        struct MapVisitor<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for MapVisitor<V> {
            type Value = BTreeMap<u32, V>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("a map with u32 keys") }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut out = BTreeMap::new();
                while let Some((key, value)) = access.next_entry::<Key, V>()? {
                    let id = match key {
                        Key::Num(n) => n,
                        Key::Str(s) => s.parse().map_err(A::Error::custom)?,
                    };
                    out.insert(id, value);
                }
                Ok(out)
            }
        }
        d.deserialize_map(MapVisitor(PhantomData))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushHistoryPatch {
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub brushes: MapDelta<u32, crate::tools::OwnBrush>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub deletion_epochs: BTreeMap<u32, u64>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub brush_names: BTreeMap<u32, (String, String, u64, u64)>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub sets: MapDelta<u32, OwnSet>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub set_names: BTreeMap<u32, (String, String)>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub set_tools: BTreeMap<u32, (Tool, Tool)>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub set_generations: BTreeMap<u32, (u64, u64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_positions: Vec<OrderDelta<Tool, SetKey>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub family_set_positions: Vec<OrderDelta<BrushSetFamily, SetKey>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub brush_positions: Vec<OrderDelta<SetKey, u32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub layouts: MapDelta<Tool, Vec<SetKey>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub family_layouts: MapDelta<BrushSetFamily, Vec<SetKey>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: MapDelta<SetKey, Vec<u32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub hidden_sets: BTreeMap<SetKey, (bool, bool)>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub hidden_brushes: BTreeMap<u32, (bool, bool)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<OrderDelta<(), u32>>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub values: BTreeMap<u32, BrushValuesDelta>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub panel: MapDelta<u32, Vec<String>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remembered_tools: MapDelta<Tool, u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remembered_groups: MapDelta<ToolGroup, u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub remembered_sets: MapDelta<SetKey, u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remembered_drawing: Option<(Option<u32>, Option<u32>)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remembered_sculpt: Option<(Option<u32>, Option<u32>)>,
}

#[derive(Default)]
struct TouchedOrder {
    sets: Vec<SetKey>,
    brushes: Vec<u32>,
    pins: Vec<u32>,
    bulk_layout: bool,
}

fn brush_values_differ(before: &ToolMemory, after: &ToolMemory, id: u32) -> bool {
    before.overrides.get(&id) != after.overrides.get(&id)
        || before.colors.get(&id) != after.colors.get(&id)
        || before.curves.get(&id) != after.curves.get(&id)
        || before.tips.get(&id) != after.tips.get(&id)
        || before.second_tips.get(&id) != after.second_tips.get(&id)
        || before.textures.get(&id) != after.textures.get(&id)
        || before.brush_types.get(&id) != after.brush_types.get(&id)
        || before.brushes.get(&id).zip(after.brushes.get(&id)).is_some_and(|(b, a)| {
            b.settings != a.settings || b.colors != a.colors || b.curves != a.curves
                || b.tip != a.tip || b.second_tip != a.second_tip || b.texture != a.texture || b.brush_type != a.brush_type
        })
}

fn strip_brush_uid(mut own: crate::tools::OwnBrush) -> crate::tools::OwnBrush {
    own.uid = None;
    own
}

fn strip_set_uid(mut set: OwnSet) -> OwnSet {
    set.uid = None;
    set
}

impl BrushHistoryPatch {
    fn diff_for_op(before: &ToolMemory, after: &ToolMemory, touched: &TouchedOrder) -> Self {
        let mut brushes = BTreeMap::new();
        let mut deletion_epochs = BTreeMap::new();
        let mut brush_names = BTreeMap::new();
        for &id in before.brushes.keys().chain(after.brushes.keys()) {
            match (before.brushes.get(&id), after.brushes.get(&id)) {
                (Some(b), None) => {
                    brushes.entry(id).or_insert((Some(strip_brush_uid(b.clone())), None));
                    if let Some(&epoch) = after.deletion_epochs.get(&id) {
                        deletion_epochs.insert(id, epoch);
                    }
                }
                (None, Some(a)) => { brushes.entry(id).or_insert((None, Some(strip_brush_uid(a.clone())))); }
                (Some(b), Some(a)) if b.base != a.base || b.meta != a.meta => {
                    brushes.entry(id).or_insert((Some(strip_brush_uid(b.clone())), Some(strip_brush_uid(a.clone()))));
                }
                (Some(b), Some(a)) if b.name != a.name => {
                    brush_names.entry(id).or_insert((b.name.clone(), a.name.clone(), b.generation, a.generation));
                }
                _ => {}
            }
        }
        let mut sets = BTreeMap::new();
        let mut set_names = BTreeMap::new();
        let mut set_tools = BTreeMap::new();
        let mut set_generations = BTreeMap::new();
        for &id in before.sets.keys().chain(after.sets.keys()) {
            match (before.sets.get(&id), after.sets.get(&id)) {
                (Some(b), None) => { sets.entry(id).or_insert((Some(strip_set_uid(b.clone())), None)); }
                (None, Some(a)) => { sets.entry(id).or_insert((None, Some(strip_set_uid(a.clone())))); }
                (Some(b), Some(a)) => {
                    if b.name != a.name { set_names.entry(id).or_insert((b.name.clone(), a.name.clone())); }
                    if b.tool != a.tool { set_tools.entry(id).or_insert((b.tool, a.tool)); }
                    if b.generation != a.generation { set_generations.entry(id).or_insert((b.generation, a.generation)); }
                }
                _ => {}
            }
        }
        let mut values = BTreeMap::new();
        let mut seen_values = BTreeSet::new();
        for &id in before.brushes.keys().chain(after.brushes.keys())
            .chain(before.overrides.keys()).chain(after.overrides.keys())
            .chain(before.colors.keys()).chain(after.colors.keys())
            .chain(before.curves.keys()).chain(after.curves.keys())
            .chain(before.tips.keys()).chain(after.tips.keys())
            .chain(before.second_tips.keys()).chain(after.second_tips.keys())
            .chain(before.textures.keys()).chain(after.textures.keys())
            .chain(before.brush_types.keys()).chain(after.brush_types.keys())
        {
            if seen_values.insert(id) && brush_values_differ(before, after, id) {
                let delta = BrushValuesDelta::diff(&before.values(id), &after.values(id));
                if !delta.is_empty() { values.insert(id, delta); }
            }
        }
        let (set_positions, family_set_positions, brush_positions, layouts, family_layouts, members) = if touched.bulk_layout {
            (
                Vec::new(),
                Vec::new(),
                Vec::new(),
                diff_map(&before.layouts, &after.layouts),
                diff_map(&before.family_layouts, &after.family_layouts),
                diff_map(&before.members, &after.members),
            )
        } else if touched.sets.is_empty() && touched.brushes.is_empty() {
            (Vec::new(), Vec::new(), Vec::new(), BTreeMap::new(), BTreeMap::new(), BTreeMap::new())
        } else {
            let before_res = ResolvedLibrary::of(before);
            let after_res = ResolvedLibrary::of(after);
            let family_set_positions = diff_order_touched(
                &touched.sets,
                |s| before_res.family_of_set(s),
                |s| after_res.family_of_set(s),
                |f| before_res.sets_of_family(f),
                |f| after_res.sets_of_family(f),
            );
            let tool_order_sets: Vec<SetKey> = touched.sets.iter().copied().filter(|&s| {
                before_res.family_of_set(s).is_none()
                    || after_res.family_of_set(s).is_none()
                    || (matches!(s, SetKey::Builtin(_)) && before_res.tool_of_set(s) != after_res.tool_of_set(s))
            }).collect();
            let set_positions = diff_order_touched(
                &tool_order_sets,
                |s| before_res.tool_of_set(s),
                |s| after_res.tool_of_set(s),
                |t| before_res.sets_of(t),
                |t| after_res.sets_of(t),
            );
            let brush_positions = diff_order_touched(
                &touched.brushes,
                |id| before_res.set_of(id),
                |id| after_res.set_of(id),
                |s| before_res.brushes_of(s),
                |s| after_res.brushes_of(s),
            );
            (set_positions, family_set_positions, brush_positions, BTreeMap::new(), BTreeMap::new(), BTreeMap::new())
        };
        let pins = diff_order_touched(
            &touched.pins,
            |id| before.pins.contains(&id).then_some(()),
            |id| after.pins.contains(&id).then_some(()),
            |_| &before.pins,
            |_| &after.pins,
        );
        Self {
            brushes,
            deletion_epochs,
            brush_names,
            sets,
            set_names,
            set_tools,
            set_generations,
            set_positions,
            family_set_positions,
            brush_positions,
            layouts,
            family_layouts,
            members,
            hidden_sets: diff_set(&before.hidden_sets, &after.hidden_sets),
            hidden_brushes: diff_set(&before.hidden_brushes, &after.hidden_brushes),
            pins,
            values,
            panel: diff_map(&before.panel, &after.panel),
            remembered_tools: diff_map(&before.tools, &after.tools),
            remembered_groups: diff_map(&before.groups, &after.groups),
            remembered_sets: diff_map(&before.remembered_sets, &after.remembered_sets),
            remembered_drawing: (before.drawing != after.drawing).then_some((before.drawing, after.drawing)),
            remembered_sculpt: (before.sculpt != after.sculpt).then_some((before.sculpt, after.sculpt)),
        }
    }

    pub(crate) fn touched_brushes(&self) -> impl Iterator<Item = u32> + '_ {
        self.brushes.keys().chain(self.brush_names.keys()).chain(self.values.keys()).copied()
    }

    pub fn can_apply(&self, current: &ToolMemory, redo: bool, l: &Localizer) -> bool {
        macro_rules! check_all { ($($f:ident),+) => { $(check_map(&current.$f, &self.$f, redo))&&+ }; }
        if !for_strict_maps!(check_all) { return false; }
        for (&id, (b, a)) in &self.brushes {
            let (expected, target) = if redo { (b, a) } else { (a, b) };
            let matches = match (current.brushes.get(&id), expected) {
                (Some(cur), Some(exp)) => same_own_brush(cur, exp) && (redo || b.is_some() || !current.has_changes(id)),
                (None, None) => if !redo && target.is_some() && let Some(&epoch) = self.deletion_epochs.get(&id) {
                    current.deleted.contains_key(&id) && current.deletion_epochs.get(&id).copied() == Some(epoch)
                } else { true },
                _ => false,
            };
            if !matches { return false; }
        }
        for (&id, (b, a, _, _)) in &self.brush_names {
            if current.brushes.get(&id).map(|o| &o.name) != Some(if redo { b } else { a }) { return false; }
        }
        let set_live = |id: u32| self.sets.get(&id).map_or_else(|| current.sets.contains_key(&id), |(b, a)| (if redo { a } else { b }).is_some());
        let brush_live = |id: u32| self.brushes.get(&id).map_or_else(|| current.exists(id), |(b, a)| (if redo { a } else { b }).is_some());
        let resolved = ResolvedLibrary::of(current);
        for (&id, (b, a)) in &self.sets {
            let (expected, target) = if redo { (b, a) } else { (a, b) };
            let matches = match (current.sets.get(&id), expected) {
                (Some(cur), Some(exp)) => {
                    same_own_set(cur, exp)
                        && (target.is_some() || redo || self.members.contains_key(&SetKey::Own(id)) || resolved.brushes_of(SetKey::Own(id)).iter().all(|&bid| !brush_live(bid)))
                }
                (None, None) => true,
                _ => false,
            };
            if !matches { return false; }
        }
        for (&id, (b, a)) in &self.set_names {
            if current.sets.get(&id).map(|s| &s.name) != Some(if redo { b } else { a }) { return false; }
        }
        for (&id, (b, a)) in &self.set_tools {
            if current.sets.get(&id).map(|s| &s.tool) != Some(if redo { b } else { a }) { return false; }
        }
        if !check_order_deltas(
            &self.set_positions, redo,
            |s| resolved.tool_of_set(s),
            |t| resolved.sets_of(t),
            |s| match s { SetKey::Builtin(_) => true, SetKey::Own(id) => set_live(id) },
            |_| true,
        ) || !check_order_deltas(
            &self.family_set_positions, redo,
            |s| resolved.family_of_set(s),
            |f| resolved.sets_of_family(f),
            |s| match s { SetKey::Builtin(_) => true, SetKey::Own(id) => set_live(id) },
            |_| true,
        ) || !check_order_deltas(
            &self.brush_positions, redo,
            |id| resolved.set_of(id),
            |s| resolved.brushes_of(s),
            brush_live,
            |s| match s { SetKey::Builtin(_) => true, SetKey::Own(id) => set_live(id) },
        ) || !check_order_deltas(
            &self.pins, redo,
            |id| current.pins.contains(&id).then_some(()),
            |_| &current.pins,
            brush_live,
            |_| true,
        ) {
            return false;
        }
        if !self.hidden_sets.iter().all(|(s, &(b, a))| current.hidden_sets.contains(s) == (if redo { b } else { a }) && match *s { SetKey::Builtin(_) => true, SetKey::Own(id) => set_live(id) || current.sets.contains_key(&id) }) {
            return false;
        }
        if !self.hidden_brushes.iter().all(|(&id, &(b, a))| current.hidden_brushes.contains(&id) == (if redo { b } else { a }) && (current.exists(id) || self.brushes.contains_key(&id))) {
            return false;
        }
        for (&id, delta) in &self.values {
            let restoring = self.brushes.get(&id).is_some_and(|(b, a)| (if redo { a } else { b }).is_some());
            if !delta.can_apply_fields(current, id, redo, !restoring) { return false; }
        }
        if !self.members.iter().all(|(&set, (b, a))| {
            let Some(list) = (if redo { a } else { b }) else { return true };
            let set_ok = match set { SetKey::Builtin(_) => true, SetKey::Own(id) => set_live(id) };
            set_ok && list.iter().all(|&id| brush_live(id))
        }) {
            return false;
        }
        self.validate_targets(current, redo, l)
    }

    fn validate_targets(&self, current: &ToolMemory, redo: bool, l: &Localizer) -> bool {
        let set_changed = !self.sets.is_empty() || !self.set_names.is_empty() || !self.set_tools.is_empty()
            || self.set_positions.iter().any(|d| d.before.map(|s| s.container) != d.after.map(|s| s.container));
        let brush_changed = !self.brushes.is_empty() || !self.brush_names.is_empty() || !self.members.is_empty()
            || self.brush_positions.iter().any(|d| d.before.map(|s| s.container) != d.after.map(|s| s.container));
        if !set_changed && !brush_changed { return true; }
        let mut sim = current.clone();
        self.apply(&mut sim, redo);
        let after = ResolvedLibrary::of(&sim);
        for d in &self.set_positions {
            if let Some(t) = if redo { d.after } else { d.before }
                && (after.tool_of_set(d.item) != Some(library_tool(t.container))
                    || after.set_name_check(&sim, Some(d.item), t.container, l).error(after.set_label(&sim, d.item, l).trim()).is_some())
            {
                return false;
            }
        }
        for &id in self.sets.keys().chain(self.set_names.keys()).chain(self.set_tools.keys()) {
            if let Some(own) = sim.sets.get(&id) {
                let key = SetKey::Own(id);
                if after.tool_of_set(key) != Some(library_tool(own.tool))
                    || after.set_name_check(&sim, Some(key), own.tool, l).error(own.name.trim()).is_some()
                {
                    return false;
                }
            }
        }
        for d in &self.brush_positions {
            if let Some(t) = if redo { d.after } else { d.before } && after.set_of(d.item) != Some(t.container) {
                return false;
            }
        }
        for id in self.brushes.keys().copied()
            .chain(self.brush_names.keys().copied())
            .chain(self.brush_positions.iter().map(|d| d.item))
            .chain(self.members.values().filter_map(|(b, a)| (if redo { a } else { b }).as_ref()).flatten().copied())
        {
            if sim.exists(id) {
                let (Some(set), Some(label)) = (after.set_of(id), sim.label(id, l)) else { return false };
                if after.brush_name_check(&sim, Some(id), set, l).error(label.trim()).is_some() { return false; }
            }
        }
        true
    }

    pub fn apply(&self, current: &mut ToolMemory, redo: bool) -> Vec<(u32, u32)> {
        let mut removed_brushes = Vec::new();
        for (&id, (b, a)) in &self.brushes {
            match if redo { a } else { b } {
                Some(own) => {
                    let mut restored = strip_brush_uid(own.clone());
                    restored.uid = current
                        .brushes
                        .get(&id)
                        .and_then(|cur| cur.uid)
                        .or_else(|| current.deleted_brush_uids.remove(&id))
                        .or(own.uid);
                    current.brushes.insert(id, restored);
                    current.deleted.remove(&id);
                    current.deletion_epochs.remove(&id);
                    current.bump_next_brush(id);
                }
                None => {
                    if let Some(removed) = current.brushes.remove(&id) {
                        current.record_tombstone(id, removed.base, removed.uid);
                        if redo && let Some(&epoch) = self.deletion_epochs.get(&id) {
                            current.deletion_epochs.insert(id, epoch);
                            current.next_deletion = current.next_deletion.max(epoch);
                        }
                        removed_brushes.push((id, removed.base));
                    }
                    current.clear_brush_overrides(id);
                    current.panel.remove(&id);
                    current.hidden_brushes.remove(&id);
                    current.recent.retain(|&e| e != id);
                    current.pins.retain(|&e| e != id);
                }
            }
        }
        for (&id, (b, a, bg, ag)) in &self.brush_names {
            if let Some(own) = current.brushes.get_mut(&id) {
                own.name = if redo { a.clone() } else { b.clone() };
                step_generation(&mut own.generation, *bg, *ag, redo);
            }
        }
        for (&id, (b, a)) in &self.sets {
            match if redo { a } else { b } {
                Some(set) => {
                    let mut restored = strip_set_uid(set.clone());
                    restored.uid = current
                        .sets
                        .get(&id)
                        .and_then(|cur| cur.uid)
                        .or_else(|| current.deleted_set_uids.remove(&id))
                        .or(set.uid);
                    current.sets.insert(id, restored);
                    current.bump_next_set(id);
                }
                None => {
                    if let Some(removed) = current.sets.remove(&id) {
                        current.record_set_tombstone(id, removed.uid);
                    }
                    current.members.remove(&SetKey::Own(id));
                    current.remembered_sets.remove(&SetKey::Own(id));
                }
            }
        }
        for (&id, (b, a)) in &self.set_names {
            if let Some(set) = current.sets.get_mut(&id) { set.name = if redo { a.clone() } else { b.clone() }; }
        }
        for (&id, (b, a)) in &self.set_tools {
            if let Some(set) = current.sets.get_mut(&id) { set.tool = if redo { *a } else { *b }; }
        }
        for (&id, &(bg, ag)) in &self.set_generations {
            if let Some(set) = current.sets.get_mut(&id) { step_generation(&mut set.generation, bg, ag, redo); }
        }
        macro_rules! apply_all { ($($f:ident),+) => { $(apply_map(&mut current.$f, &self.$f, redo);)+ }; }
        for_strict_maps!(apply_all);
        if !self.set_positions.is_empty() {
            let resolved = ResolvedLibrary::of(current);
            let eraser_deltas: Vec<_> = self.set_positions.iter().filter(|d| {
                d.before.is_some_and(|s| BrushSetFamily::of_tool(s.container).is_none())
                    || d.after.is_some_and(|s| BrushSetFamily::of_tool(s.container).is_none())
            }).cloned().collect();
            if !eraser_deltas.is_empty() {
                let mut lists: BTreeMap<Tool, Vec<SetKey>> = BTreeMap::from([(Tool::Eraser, resolved.sets_of(Tool::Eraser).to_vec())]);
                apply_order_deltas(&mut lists, &eraser_deltas, redo);
                let list = lists.remove(&Tool::Eraser).unwrap_or_default();
                let defaults: Vec<SetKey> = ToolGroup::ALL.into_iter().filter(|g| library_tool(g.tool()) == Tool::Eraser).map(SetKey::Builtin).collect();
                if list == defaults { current.layouts.remove(&Tool::Eraser); } else { current.layouts.insert(Tool::Eraser, list); }
            }
            for delta in &self.set_positions {
                let SetKey::Builtin(group) = delta.item else { continue };
                let Some(target) = (if redo { delta.after } else { delta.before }) else { continue };
                if BrushSetFamily::of_tool(target.container).is_some() {
                    current.assign_builtin_tool_membership(group, target.container);
                }
            }
        }
        if !self.family_set_positions.is_empty() {
            let resolved = ResolvedLibrary::of(current);
            let mut touched_families = BTreeSet::new();
            for delta in &self.family_set_positions {
                if let Some(s) = delta.before { touched_families.insert(s.container); }
                if let Some(s) = delta.after { touched_families.insert(s.container); }
            }
            let mut lists: BTreeMap<BrushSetFamily, Vec<SetKey>> = touched_families.into_iter()
                .map(|f| (f, resolved.sets_of_family(f).to_vec())).collect();
            apply_order_deltas(&mut lists, &self.family_set_positions, redo);
            for (family, list) in lists {
                current.write_family_layout(family, list);
            }
        }
        if !self.brush_positions.is_empty() {
            let resolved = ResolvedLibrary::of(current);
            let mut touched_sets = BTreeSet::new();
            for delta in &self.brush_positions {
                if let Some(s) = delta.before { touched_sets.insert(s.container); }
                if let Some(s) = delta.after { touched_sets.insert(s.container); }
            }
            let mut lists: BTreeMap<SetKey, Vec<u32>> = touched_sets.iter().map(|&s| (s, resolved.brushes_of(s).to_vec())).collect();
            apply_order_deltas(&mut lists, &self.brush_positions, redo);
            for (set, list) in lists {
                match set {
                    SetKey::Own(id) if !current.sets.contains_key(&id) => { current.members.remove(&set); }
                    SetKey::Builtin(g) if list == tools::group_presets(g).collect::<Vec<_>>() => { current.members.remove(&set); }
                    _ => { current.members.insert(set, list); }
                }
            }
        }
        for (&set, &(b, a)) in &self.hidden_sets {
            if if redo { a } else { b } { current.hidden_sets.insert(set); } else { current.hidden_sets.remove(&set); }
        }
        for (&id, &(b, a)) in &self.hidden_brushes {
            if if redo { a } else { b } { current.hidden_brushes.insert(id); } else { current.hidden_brushes.remove(&id); }
        }
        if !self.pins.is_empty() {
            let mut lists = BTreeMap::from([((), std::mem::take(&mut current.pins))]);
            apply_order_deltas(&mut lists, &self.pins, redo);
            current.pins = lists.remove(&()).unwrap_or_default();
        }
        for (&id, delta) in &self.values {
            delta.apply(current, id, redo);
        }
        restore_remembered_map(&mut current.tools, &self.remembered_tools, redo);
        restore_remembered_map(&mut current.groups, &self.remembered_groups, redo);
        restore_remembered_map(&mut current.remembered_sets, &self.remembered_sets, redo);
        restore_remembered_opt(&mut current.drawing, self.remembered_drawing, redo);
        restore_remembered_opt(&mut current.sculpt, self.remembered_sculpt, redo);
        current.reconcile_remembered();
        removed_brushes
    }
}

fn default_true() -> bool { true }
fn is_true(v: &bool) -> bool { *v }

pub(crate) type SlotDelta = (crate::ToolSlotId, Option<crate::ToolVariant>, Option<crate::ToolVariant>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "value", rename_all = "snake_case")]
pub enum BrushLibraryOp {
    NewSet { tool: Tool },
    RenameSet { set: SetKey, name: String },
    DuplicateSet { set: SetKey },
    DeleteSet {
        set: SetKey,
        mode: DeleteSetMode,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_generation: Option<u64>,
    },
    MoveSet { set: SetKey, tool: Tool },
    ReorderSet {
        set: SetKey,
        to_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        family: Option<BrushSetFamily>,
        #[serde(default = "default_true", skip_serializing_if = "is_true")]
        include_hidden: bool,
    },
    StepSet {
        set: SetKey,
        delta: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        family: Option<BrushSetFamily>,
        #[serde(default = "default_true", skip_serializing_if = "is_true")]
        include_hidden: bool,
    },
    SetHiddenSet { set: SetKey, hidden: bool },
    MoveBrushes { ids: Vec<u32>, destination: SetKey, index: Option<usize> },
    CopyBrushes { ids: Vec<u32>, destination: SetKey, index: Option<usize> },
    ReorderBrush { id: u32, set: SetKey, to_index: usize },
    StepBrushes { ids: Vec<u32>, set: SetKey, delta: i32 },
    SetHiddenBrushes { ids: Vec<u32>, hidden: bool },
    SetPin { id: u32, pinned: bool },
    RestoreBuiltinLayout,
    DuplicateBrush { id: u32, save_as_new: bool },
    RenameBrush { id: u32, name: String },
    UpdateDefault { id: u32 },
    DeleteBrush { id: u32 },
    DeleteBrushes { ids: Vec<u32> },
    ApplyHistory {
        redo: bool,
        step_id: u64,
        label: String,
        target_brush: Option<u32>,
        target_set: Option<SetKey>,
        patch: Box<BrushHistoryPatch>,
        slot_changes: Vec<SlotDelta>,
    },
    ApplyValuesHistory {
        redo: bool,
        step_id: u64,
        preset: u32,
        delta: Box<BrushValuesDelta>,
    },
    EnsureUids { brushes: Vec<u32>, sets: Vec<u32> },
    ImportPack { files: Vec<crate::brush_pack::ImportPackFilePlan> },
    RestoreBackup { manifest: Box<crate::brush_pack::BrushArchiveManifest>, mode: crate::brush_pack::RestoreBackupMode },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BrushOpEffect {
    #[default]
    None,
    CreatedSet(Tool, SetKey),
    MovedSet(Tool, SetKey),
    RenamedSet(SetKey),
    DuplicatedBrush(u32),
    RenamedBrush(u32),
    UpdatedDefault(u32),
    ClearedSelection,
    Unselected(Vec<u32>),
    Deleted { brushes: Vec<(u32, u32)>, source_tool: Option<Tool>, notice: String },
    History { redo: bool, step_id: u64, applied_values: Option<u32> },
    EnsuredUids { brushes: Vec<(u32, PortableId)>, sets: Vec<(u32, PortableId)> },
    Imported { count: usize, first_brush: Option<u32>, first_set: Option<SetKey>, notice: String },
    RestoredBackup { mode: crate::brush_pack::RestoreBackupMode, tiles: Vec<(String, Vec<SetKey>)>, notice: String },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushLibraryReceipt {
    pub changed: bool,
    pub label: String,
    pub target_brush: Option<u32>,
    pub target_set: Option<SetKey>,
    pub patch: BrushHistoryPatch,
    pub slot_changes: Vec<SlotDelta>,
    pub effect: BrushOpEffect,
}

fn reconcile_slots(tool_slots: &mut crate::ToolSlotMemory, tools: &ToolMemory, deleted: &[(u32, u32)]) -> Vec<SlotDelta> {
    let before = tool_slots.choices.clone();
    for variant in tool_slots.choices.values_mut() {
        if let crate::ToolVariant::BrushPreset { id } = *variant
            && let Some(&base) = deleted.iter().find(|(d, _)| *d == id).map(|(_, b)| b)
        {
            *variant = crate::ToolVariant::BrushPreset { id: base };
        }
    }
    crate::EditingState::repair_tool_slots(tool_slots, tools, &ResolvedLibrary::of(tools));
    crate::ToolSlotId::ALL.into_iter().filter_map(|slot| {
        let (b, a) = (before.get(&slot).copied(), tool_slots.choices.get(&slot).copied());
        (b != a).then_some((slot, b, a))
    }).collect()
}

fn apply_patch_with_slots(
    patch: &BrushHistoryPatch,
    slot_changes: &[SlotDelta],
    tools: &mut ToolMemory,
    tool_slots: &mut crate::ToolSlotMemory,
    redo: bool,
) {
    let removed = patch.apply(tools, redo);
    let resolved = ResolvedLibrary::of(tools);
    for &(slot, before_v, after_v) in slot_changes {
        let (expected, target) = if redo { (before_v, after_v) } else { (after_v, before_v) };
        if tool_slots.choices.get(&slot).copied() == expected {
            match target.filter(|v| slot.member_in_library(*v, tools, &resolved).is_some()) {
                Some(v) => { tool_slots.remember(slot, v); }
                None => { tool_slots.choices.remove(&slot); }
            }
        }
    }
    if !removed.is_empty() {
        reconcile_slots(tool_slots, tools, &removed);
    }
}

impl BrushLibraryReceipt {
    pub(crate) fn replay_committed(&self, tools: &mut ToolMemory, tool_slots: &mut crate::ToolSlotMemory) {
        if let BrushOpEffect::EnsuredUids { brushes, sets } = &self.effect {
            for &(id, uid) in brushes {
                if let Some(own) = tools.brushes.get_mut(&id) { own.uid = Some(uid); }
            }
            for &(id, uid) in sets {
                if let Some(set) = tools.sets.get_mut(&id) { set.uid = Some(uid); }
            }
            return;
        }
        if self.changed && !matches!(self.effect, BrushOpEffect::History { .. }) {
            apply_patch_with_slots(&self.patch, &self.slot_changes, tools, tool_slots, true);
        }
    }
}

impl BrushLibraryOp {
    pub fn history_step_id(&self) -> Option<u64> {
        match self {
            Self::ApplyHistory { step_id, .. } | Self::ApplyValuesHistory { step_id, .. } => Some(*step_id),
            _ => None,
        }
    }

    pub fn apply_editing(&self, editing: &mut crate::EditingState, l: &Localizer) -> Result<BrushLibraryReceipt, String> {
        let receipt = self.apply(&mut editing.tools, &mut editing.tool_slots, l)?;
        if !editing.tools.exists(editing.preset) {
            editing.preset = match &receipt.effect {
                BrushOpEffect::Deleted { brushes, source_tool, .. } => brushes.iter()
                    .find(|(id, _)| *id == editing.preset).map(|(_, base)| *base)
                    .or_else(|| source_tool.map(|t| editing.tools.tool(t)))
                    .unwrap_or_else(|| editing.tools.tool(Tool::Pencil)),
                _ => editing.tools.deleted.get(&editing.preset).copied()
                    .or_else(|| receipt.target_brush.filter(|id| editing.tools.exists(*id)))
                    .unwrap_or_else(|| editing.tools.tool(Tool::Pencil)),
            };
        }
        Ok(receipt)
    }

    pub fn apply(&self, tools: &mut ToolMemory, tool_slots: &mut crate::ToolSlotMemory, l: &Localizer) -> Result<BrushLibraryReceipt, String> {
        let before = tools.clone();
        let mut r = BrushLibraryReceipt::default();
        let mut deleted = Vec::new();
        let mut touched = TouchedOrder::default();
        match self {
            Self::NewSet { tool } => {
                let tool = library_tool(*tool);
                let key = tools.new_set(tool, l)?;
                touched.sets.push(key);
                (r.changed, r.label, r.target_set, r.effect) = (true, l.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string(), Some(key), BrushOpEffect::CreatedSet(tool, key));
            }
            Self::RenameSet { set, name } => {
                tools.rename_set(*set, name, l)?;
                (r.changed, r.label, r.target_set, r.effect) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_RENAME, name.trim()), Some(*set), BrushOpEffect::RenamedSet(*set));
            }
            Self::DuplicateSet { set } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                let key = tools.duplicate_set(*set, l)?;
                let tool = ResolvedLibrary::of(tools).tool_of_set(key).unwrap_or(Tool::Pen);
                touched.sets.push(key);
                touched.brushes = tools.members.get(&key).cloned().unwrap_or_default();
                (r.changed, r.label, r.target_set, r.effect) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_DUPLICATE, &name), Some(key), BrushOpEffect::CreatedSet(tool, key));
            }
            Self::DeleteSet { set, mode, expected_generation } => {
                if let Some(expected) = *expected_generation && tools.set_generation(*set) != expected {
                    return Err(l.text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string());
                }
                let resolved_before = ResolvedLibrary::of(tools);
                let name = resolved_before.set_label(tools, *set, l);
                let source_tool = resolved_before.tool_of_set(*set).ok_or("Unknown brush set")?;
                touched.sets.push(*set);
                touched.brushes = resolved_before.brushes_of(*set).to_vec();
                deleted = tools.delete_set(*set, *mode, l)?.into_iter().map(|id| (id, before.base_id(id))).collect();
                touched.pins = deleted.iter().map(|&(id, _)| id).collect();
                (r.changed, r.label, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_DELETE, &name), Some(*set));
                r.effect = BrushOpEffect::Deleted { brushes: deleted.clone(), source_tool: Some(source_tool), notice: format_name_msg(l, MessageId::BRUSH_SETTINGS_DELETED, &name) };
            }
            Self::MoveSet { set, tool } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                if tools.move_set(*set, *tool, l)? {
                    touched.sets.push(*set);
                    (r.changed, r.label, r.target_set, r.effect) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_MOVE, &name), Some(*set), BrushOpEffect::MovedSet(library_tool(*tool), *set));
                }
            }
            Self::ReorderSet { set, to_index, family, include_hidden } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                let displaced = tools.reorder_set_scoped_displaced(*set, *to_index, *family, *include_hidden)?;
                if !displaced.is_empty() {
                    touched.sets.extend(displaced);
                    (r.changed, r.label, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_REORDER, &name), Some(*set));
                }
            }
            Self::StepSet { set, delta, family, include_hidden } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                let displaced = tools.step_set_scoped_displaced(*set, *delta, *family, *include_hidden)?;
                if !displaced.is_empty() {
                    touched.sets.extend(displaced);
                    (r.changed, r.label, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_MOVE, &name), Some(*set));
                }
            }
            Self::SetHiddenSet { set, hidden } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                if tools.set_hidden_set(*set, *hidden)? {
                    let msg = if *hidden { MessageId::BRUSH_LIBRARY_STEP_HIDE } else { MessageId::BRUSH_LIBRARY_STEP_SHOW };
                    (r.changed, r.label, r.target_set) = (true, format_name_msg(l, msg, &name), Some(*set));
                }
            }
            Self::MoveBrushes { ids, destination, index } => {
                let label = format_batch_step(tools, ids, MessageId::BRUSH_LIBRARY_STEP_MOVE, MessageId::BRUSH_LIBRARY_STEP_MOVE_MANY, l);
                if tools.move_brushes(ids, *destination, *index, l)? {
                    touched.brushes = dedup_ids(ids);
                    (r.changed, r.label, r.target_brush, r.target_set, r.effect) = (true, label, ids.first().copied(), Some(*destination), BrushOpEffect::ClearedSelection);
                }
            }
            Self::CopyBrushes { ids, destination, index } => {
                let label = format_batch_step(tools, ids, MessageId::BRUSH_LIBRARY_STEP_COPY, MessageId::BRUSH_LIBRARY_STEP_COPY_MANY, l);
                let created = tools.copy_brushes(ids, *destination, *index, l)?;
                if !created.is_empty() {
                    touched.brushes = created.clone();
                    (r.changed, r.label, r.target_brush, r.target_set, r.effect) = (true, label, created.first().copied(), Some(*destination), BrushOpEffect::ClearedSelection);
                }
            }
            Self::ReorderBrush { id, set, to_index } => {
                let name = tools.label(*id, l).unwrap_or_default();
                if tools.reorder_brush(*id, *set, *to_index)? {
                    touched.brushes.push(*id);
                    (r.changed, r.label, r.target_brush, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_REORDER, &name), Some(*id), Some(*set));
                }
            }
            Self::StepBrushes { ids, set, delta } => {
                let label = format_batch_step(tools, ids, MessageId::BRUSH_LIBRARY_STEP_MOVE, MessageId::BRUSH_LIBRARY_STEP_MOVE_MANY, l);
                if tools.step_brushes(ids, *set, *delta)? {
                    touched.brushes = dedup_ids(ids);
                    (r.changed, r.label, r.target_brush, r.target_set) = (true, label, ids.first().copied(), Some(*set));
                }
            }
            Self::SetHiddenBrushes { ids, hidden } => {
                let label = if *hidden {
                    format_batch_step(tools, ids, MessageId::BRUSH_LIBRARY_STEP_HIDE, MessageId::BRUSH_LIBRARY_STEP_HIDE_MANY, l)
                } else {
                    format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_SHOW, &ids.first().and_then(|&id| tools.label(id, l)).unwrap_or_default())
                };
                if tools.set_hidden_brushes(ids, *hidden)? {
                    (r.changed, r.label, r.target_brush) = (true, label, ids.first().copied());
                    if *hidden { r.effect = BrushOpEffect::Unselected(ids.clone()); }
                }
            }
            Self::SetPin { id, pinned } => {
                let name = tools.label(*id, l).unwrap_or_default();
                if tools.set_pin(*id, *pinned)? {
                    touched.pins.push(*id);
                    let msg = if *pinned { MessageId::BRUSH_LIBRARY_STEP_PIN } else { MessageId::BRUSH_LIBRARY_STEP_UNPIN };
                    (r.changed, r.label, r.target_brush) = (true, format_name_msg(l, msg, &name), Some(*id));
                }
            }
            Self::RestoreBuiltinLayout => if tools.restore_builtin_layout() {
                touched.bulk_layout = true;
                (r.changed, r.label) = (true, l.text(MessageId::BRUSH_LIBRARY_RESTORE_BUILTIN_LAYOUT).trim_end_matches('…').to_string());
            },
            Self::DuplicateBrush { id, save_as_new } => {
                if *save_as_new && !tools.has_changes(*id) { return Err("This brush has no changes to save".into()); }
                let name = tools.label(*id, l).unwrap_or_default();
                let copy = tools.duplicate(*id, l)?;
                if *save_as_new { tools.clear_changes(*id); }
                touched.brushes.push(copy);
                let msg = if *save_as_new { MessageId::BRUSH_LIBRARY_STEP_SAVE } else { MessageId::BRUSH_LIBRARY_STEP_DUPLICATE };
                (r.changed, r.label, r.target_brush, r.target_set, r.effect) = (true, format_name_msg(l, msg, &name), Some(copy), tools.set_of(copy), BrushOpEffect::DuplicatedBrush(copy));
            }
            Self::RenameBrush { id, name } => {
                tools.rename(*id, name, l)?;
                (r.changed, r.label, r.target_brush, r.target_set, r.effect) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_RENAME, name.trim()), Some(*id), tools.set_of(*id), BrushOpEffect::RenamedBrush(*id));
            }
            Self::UpdateDefault { id } => {
                let name = tools.label(*id, l).unwrap_or_default();
                tools.update_default(*id)?;
                (r.changed, r.label, r.target_brush, r.target_set, r.effect) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_SAVE, &name), Some(*id), tools.set_of(*id), BrushOpEffect::UpdatedDefault(*id));
            }
            Self::DeleteBrush { id } => {
                let set = tools.set_of(*id);
                let name = tools.label(*id, l).unwrap_or_default();
                let base = tools.delete(*id).ok_or("Only your own brushes can be deleted")?;
                deleted.push((*id, base));
                touched.brushes.push(*id);
                touched.pins.push(*id);
                (r.changed, r.label, r.target_brush, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_DELETE, &name), Some(*id), set);
                r.effect = BrushOpEffect::Deleted { brushes: deleted.clone(), source_tool: None, notice: format_name_msg(l, MessageId::BRUSH_SETTINGS_DELETED, &name) };
            }
            Self::DeleteBrushes { ids } => {
                let own_ids: Vec<u32> = dedup_ids(ids).into_iter().filter(|id| tools.brushes.contains_key(id)).collect();
                if own_ids.is_empty() { return Err("Only your own brushes can be deleted".into()); }
                let label = format_batch_step(tools, &own_ids, MessageId::BRUSH_LIBRARY_STEP_DELETE, MessageId::BRUSH_LIBRARY_STEP_DELETE_MANY, l);
                let notice = if own_ids.len() == 1 {
                    format_name_msg(l, MessageId::BRUSH_SETTINGS_DELETED, &tools.label(own_ids[0], l).unwrap_or_default())
                } else {
                    label.clone()
                };
                for &id in &own_ids {
                    if let Some(base) = tools.delete(id) {
                        deleted.push((id, base));
                        touched.brushes.push(id);
                        touched.pins.push(id);
                    }
                }
                (r.changed, r.label, r.target_brush) = (true, label, own_ids.first().copied());
                r.effect = BrushOpEffect::Deleted { brushes: deleted.clone(), source_tool: None, notice };
            }
            Self::ApplyHistory { redo, step_id, label, target_brush, target_set, patch, slot_changes } => {
                if !patch.can_apply(tools, *redo, l) {
                    return Err(l.text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string());
                }
                apply_patch_with_slots(patch, slot_changes, tools, tool_slots, *redo);
                (r.changed, r.label, r.target_brush, r.target_set) = (true, label.clone(), *target_brush, *target_set);
                r.effect = BrushOpEffect::History { redo: *redo, step_id: *step_id, applied_values: None };
                return Ok(r);
            }
            Self::ApplyValuesHistory { redo, step_id, preset, delta } => {
                if !delta.can_apply(tools, *preset, *redo) {
                    return Err(l.text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string());
                }
                delta.apply(tools, *preset, *redo);
                (r.changed, r.target_brush) = (true, Some(*preset));
                r.effect = BrushOpEffect::History { redo: *redo, step_id: *step_id, applied_values: Some(*preset) };
                return Ok(r);
            }
            Self::EnsureUids { brushes, sets } => {
                r.effect = BrushOpEffect::EnsuredUids {
                    brushes: brushes.iter().filter_map(|&id| tools.ensure_brush_uid(id).map(|u| (id, u))).collect(),
                    sets: sets.iter().filter_map(|&id| tools.ensure_set_uid(id).map(|u| (id, u))).collect(),
                };
                return Ok(r);
            }
            Self::ImportPack { files } => {
                let imported = crate::brush_pack::apply_import_pack(tools, files, l)?;
                let (count, resolved_after) = (imported.created_brushes.len(), ResolvedLibrary::of(tools));
                let set_names: Vec<String> = imported.target_sets.iter().map(|&s| resolved_after.set_label(tools, s, l).to_string()).collect();
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("count", count as i64);
                let label = l.format(MessageId::BRUSH_LIBRARY_STEP_IMPORT, &args);
                args.set("sets", set_names.join(", "));
                let notice = l.format(MessageId::BRUSH_LIBRARY_NOTICE_IMPORTED, &args);
                (touched.sets, touched.brushes) = (imported.created_sets, imported.created_brushes.clone());
                let (first_brush, first_set) = (imported.created_brushes.first().copied(), imported.target_sets.first().copied());
                (r.changed, r.label, r.target_brush, r.target_set) = (true, label, first_brush, first_set);
                r.effect = BrushOpEffect::Imported { count, first_brush, first_set, notice };
            }
            Self::RestoreBackup { manifest, mode } => {
                let restored = crate::brush_pack::apply_restore_backup(tools, manifest, *mode, l)?;
                r.changed = restored.changed;
                if restored.changed {
                    (touched.bulk_layout, touched.pins, r.label) = (true, restored.touched_pins, l.text(MessageId::BRUSH_LIBRARY_STEP_RESTORE).to_string());
                }
                r.effect = BrushOpEffect::RestoredBackup { mode: *mode, tiles: restored.resolved_tiles, notice: l.text(MessageId::BRUSH_LIBRARY_NOTICE_RESTORED).to_string() };
            }
        }
        if r.changed {
            r.slot_changes = reconcile_slots(tool_slots, tools, &deleted);
            r.patch = BrushHistoryPatch::diff_for_op(&before, tools, &touched);
        }
        Ok(r)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BrushHistoryKind {
    Values { preset: u32, delta: Box<BrushValuesDelta> },
    Patch {
        patch: Box<BrushHistoryPatch>,
        deleted_bookmarks: Vec<(u32, SliderBookmarks)>,
        slot_changes: Vec<SlotDelta>,
        before_active: u32,
        fallback_active: Option<u32>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrushHistoryEntry {
    pub id: u64,
    pub label: String,
    pub target_brush: Option<u32>,
    pub target_set: Option<SetKey>,
    pub kind: BrushHistoryKind,
}

impl BrushHistoryEntry {
    fn can_apply(&self, current: &ToolMemory, redo: bool, l: &Localizer) -> bool {
        match &self.kind {
            BrushHistoryKind::Values { preset, delta } => delta.can_apply(current, *preset, redo),
            BrushHistoryKind::Patch { patch, .. } => patch.can_apply(current, redo, l),
        }
    }
    fn apply_sim(&self, sim: &mut ToolMemory, redo: bool) {
        match &self.kind {
            BrushHistoryKind::Values { preset, delta } => delta.apply(sim, *preset, redo),
            BrushHistoryKind::Patch { patch, .. } => { patch.apply(sim, redo); }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BrushCoalesce { preset: u32, key: String }

#[derive(Clone, Debug, PartialEq)]
struct InFlightStep {
    redo: bool,
    entry: BrushHistoryEntry,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CommittedBrushStep {
    pub restore_bookmarks: Vec<(u32, SliderBookmarks)>,
    pub forget_bookmarks: Vec<u32>,
    pub before_active: Option<u32>,
    pub fallback_active: Option<u32>,
    pub values_delta: Option<BrushValuesDelta>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PendingBrushOpKind {
    Brush,
    Tile,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum QueuedBrushInput {
    Action(UiAction),
    TipImported { preset: u32, target: crate::TipTarget, asset: String, replace_first: bool },
    TextureImported { preset: u32, asset: String },
    CommitSpring,
    ResetBrushes,
    RememberToolSlots,
    CancelWorkspaceGesture,
}

pub fn apply_library_set_tile(
    layout: &mut crate::DockLayout,
    set: SetKey,
    add: bool,
    set_exists: bool,
) -> Result<bool, String> {
    apply_library_set_tiles(layout, &[(set, add)], |_| set_exists)
}

pub fn apply_library_set_tiles(
    layout: &mut crate::DockLayout,
    changes: &[(SetKey, bool)],
    set_exists: impl Fn(SetKey) -> bool,
) -> Result<bool, String> {
    let mut changed = false;
    for &(set, add) in changes {
        let control = crate::ToolbarControl::BrushSet { set };
        let existing = layout
            .panels
            .iter()
            .find_map(|p| p.tiles().iter().find(|t| t.control == control && t.library_added).map(|t| (p.id, t.id)));
        if add {
            if !set_exists(set) { return Err("Unknown brush set".into()); }
            if existing.is_some() { continue; }
            let panel = layout
                .panels
                .iter()
                .find(|p| p.id == crate::Panel::Toolbar)
                .or_else(|| layout.panels.iter().find(|p| p.id.kind() == crate::PanelKind::Tiles))
                .map(|p| p.id)
                .ok_or("No toolbar is available in this workspace")?;
            layout.insert_library_tool(panel, control)?;
            changed = true;
        } else if let Some((panel, tile_id)) = existing {
            layout.remove_tool(panel, tile_id)?;
            changed = true;
        }
    }
    Ok(changed)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BrushWindowHistory {
    next_id: u64,
    seen: BTreeMap<u32, BrushValues>,
    last_coalesce: Option<BrushCoalesce>,
    undo: Vec<BrushHistoryEntry>,
    redo: Vec<BrushHistoryEntry>,
    in_flight: VecDeque<InFlightStep>,
}

fn revalidate_stack(stack: &mut Vec<BrushHistoryEntry>, current: &ToolMemory, redo: bool, l: &Localizer) {
    let mut sim = current.clone();
    let mut kept = Vec::with_capacity(stack.len());
    for entry in stack.drain(..).rev() {
        if entry.can_apply(&sim, redo, l) {
            entry.apply_sim(&mut sim, redo);
            kept.push(entry);
        }
    }
    kept.reverse();
    *stack = kept;
}

impl BrushWindowHistory {
    fn alloc_id(&mut self) -> u64 { self.next_id = self.next_id.wrapping_add(1).max(1); self.next_id }
    pub fn seed(&mut self, preset: u32, values: &BrushValues) { self.seen.insert(preset, values.clone()); }
    pub fn break_coalescing(&mut self) { self.last_coalesce = None; }
    pub fn latest_step_id(&self) -> Option<u64> { self.undo.last().map(|e| e.id) }
    pub fn can(&self, redo: bool) -> bool { if redo { !self.redo.is_empty() } else { !self.undo.is_empty() } }
    pub fn next_label(&self, redo: bool) -> Option<&str> { (if redo { self.redo.last() } else { self.undo.last() }).map(|e| e.label.as_str()) }

    fn push_entry(&mut self, entry: BrushHistoryEntry) {
        self.undo.push(entry);
        if self.undo.len() > MAX_HISTORY_STEPS { self.undo.remove(0); }
        self.redo.clear();
    }

    pub fn observe(&mut self, preset: u32, current: &BrushValues, label: impl FnOnce(Option<&str>) -> String) -> Option<u64> {
        let Some(previous) = self.seen.get(&preset) else {
            self.seen.insert(preset, current.clone());
            return None;
        };
        let active_coalesce = self.last_coalesce.as_ref().filter(|c| c.preset == preset).map(|c| c.key.as_str());
        let delta = BrushValuesDelta::diff_with_coalescing(previous, current, active_coalesce);
        self.seen.insert(preset, current.clone());
        if delta.is_empty() {
            return None;
        }
        let single = delta.single_coalesce_key();
        let coalesce = single.as_ref().map(|key| BrushCoalesce { preset, key: key.clone() });
        if let Some(key) = &coalesce
            && self.last_coalesce.as_ref() == Some(key)
            && let Some(top) = self.undo.last_mut()
            && let BrushHistoryKind::Values { preset: tp, delta: top_delta } = &mut top.kind
            && *tp == preset
        {
            top_delta.merge(delta);
            self.redo.clear();
            if top_delta.is_empty() {
                self.undo.pop();
                self.last_coalesce = None;
                return None;
            }
            return Some(top.id);
        }
        let step_id = self.alloc_id();
        self.push_entry(BrushHistoryEntry {
            id: step_id, label: label(single.as_deref()), target_brush: Some(preset), target_set: None,
            kind: BrushHistoryKind::Values { preset, delta: Box::new(delta) },
        });
        self.last_coalesce = coalesce;
        Some(step_id)
    }

    pub fn record_values_step(&mut self, preset: u32, before: BrushValues, after: BrushValues, label: String) -> Option<u64> {
        self.record_values_step_with_working(preset, before, after, label, false)
    }

    pub fn record_values_step_with_working(
        &mut self,
        preset: u32,
        before: BrushValues,
        after: BrushValues,
        label: String,
        include_working: bool,
    ) -> Option<u64> {
        let delta = BrushValuesDelta::diff_with_options(&before, &after, None, include_working);
        self.seen.insert(preset, after);
        if delta.is_empty() { return None; }
        self.last_coalesce = None;
        let id = self.alloc_id();
        self.push_entry(BrushHistoryEntry {
            id, label, target_brush: Some(preset), target_set: None,
            kind: BrushHistoryKind::Values { preset, delta: Box::new(delta) },
        });
        Some(id)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_patch(
        &mut self,
        label: String,
        target_brush: Option<u32>,
        target_set: Option<SetKey>,
        patch: BrushHistoryPatch,
        deleted_bookmarks: Vec<(u32, SliderBookmarks)>,
        slot_changes: Vec<SlotDelta>,
        before_active: u32,
        fallback_active: Option<u32>,
        current: &ToolMemory,
    ) -> u64 {
        let id = self.alloc_id();
        self.last_coalesce = None;
        for brush_id in patch.touched_brushes() {
            if current.exists(brush_id) { self.seen.insert(brush_id, current.values(brush_id)); } else { self.seen.remove(&brush_id); }
        }
        self.push_entry(BrushHistoryEntry {
            id, label, target_brush, target_set,
            kind: BrushHistoryKind::Patch { patch: Box::new(patch), deleted_bookmarks, slot_changes, before_active, fallback_active },
        });
        id
    }

    pub fn take_op(&mut self, redo: bool) -> Option<BrushLibraryOp> {
        let entry = if redo { self.redo.pop() } else { self.undo.pop() }?;
        self.last_coalesce = None;
        let op = match &entry.kind {
            BrushHistoryKind::Values { preset, delta } => BrushLibraryOp::ApplyValuesHistory {
                redo, step_id: entry.id, preset: *preset, delta: delta.clone(),
            },
            BrushHistoryKind::Patch { patch, slot_changes, .. } => BrushLibraryOp::ApplyHistory {
                redo, step_id: entry.id, label: entry.label.clone(),
                target_brush: entry.target_brush, target_set: entry.target_set,
                patch: patch.clone(), slot_changes: slot_changes.clone(),
            },
        };
        self.in_flight.push_back(InFlightStep { redo, entry });
        Some(op)
    }

    pub(crate) fn replay_in_flight(
        &self,
        redo: bool,
        step_id: u64,
        tools: &mut ToolMemory,
        tool_slots: &mut crate::ToolSlotMemory,
    ) {
        let Some(step) = self.in_flight.iter().find(|s| s.redo == redo && s.entry.id == step_id) else {
            return;
        };
        match &step.entry.kind {
            BrushHistoryKind::Values { preset, delta } => delta.apply(tools, *preset, redo),
            BrushHistoryKind::Patch { patch, slot_changes, .. } => {
                apply_patch_with_slots(patch, slot_changes, tools, tool_slots, redo);
            }
        }
    }

    pub fn commit_step(&mut self, redo: bool, step_id: u64, current: &ToolMemory) -> Option<CommittedBrushStep> {
        let pos = self.in_flight.iter().position(|s| s.redo == redo && s.entry.id == step_id)?;
        let mut entry = self.in_flight.remove(pos)?.entry;
        self.last_coalesce = None;
        let committed = match &mut entry.kind {
            BrushHistoryKind::Values { preset, delta } => {
                self.seen.insert(*preset, current.values(*preset));
                CommittedBrushStep {
                    values_delta: Some((**delta).clone()),
                    ..CommittedBrushStep::default()
                }
            }
            BrushHistoryKind::Patch { patch, deleted_bookmarks, before_active, fallback_active, .. } => {
                if redo {
                    for (&id, (b, a)) in &patch.brushes {
                        if b.is_some() && a.is_none()
                            && let Some(&epoch) = current.deletion_epochs.get(&id)
                        {
                            patch.deletion_epochs.insert(id, epoch);
                        }
                    }
                }
                for id in patch.touched_brushes() {
                    if current.exists(id) { self.seen.insert(id, current.values(id)); } else { self.seen.remove(&id); }
                }
                CommittedBrushStep {
                    restore_bookmarks: if redo { Vec::new() } else { deleted_bookmarks.clone() },
                    forget_bookmarks: if redo { deleted_bookmarks.iter().map(|(id, _)| *id).collect() } else { Vec::new() },
                    before_active: Some(*before_active),
                    fallback_active: *fallback_active,
                    values_delta: None,
                }
            }
        };
        if redo { self.undo.push(entry); } else { self.redo.push(entry); }
        Some(committed)
    }

    pub fn reject_step(&mut self, step_id: u64, current: &ToolMemory, l: &Localizer) -> bool {
        let Some(pos) = self.in_flight.iter().position(|s| s.entry.id == step_id) else {
            return false;
        };
        let step = self.in_flight.remove(pos).unwrap();
        self.last_coalesce = None;
        if step.entry.can_apply(current, step.redo, l) {
            if step.redo { self.redo.push(step.entry); } else { self.undo.push(step.entry); }
            false
        } else {
            true
        }
    }

    pub fn revalidate(&mut self, current: &ToolMemory, l: &Localizer) -> bool {
        let before = self.undo.len() + self.redo.len();
        revalidate_stack(&mut self.undo, current, false, l);
        revalidate_stack(&mut self.redo, current, true, l);
        self.seen.retain(|&p, v| current.exists(p).then(|| *v = current.values(p)).is_some());
        self.last_coalesce = None;
        self.undo.len() + self.redo.len() != before
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BrushLibrarySheet {
    DeleteSet { set: SetKey, destination: Option<SetKey>, expected_generation: u64 },
    AddBrushes { destination: SetKey, query: String, selected: BTreeSet<u32> },
    RestoreLayout,
    Import {
        token: u64, files: Vec<crate::brush_pack::ImportFileSummary>, capacity: crate::paper_library::BrushAssetCapacity,
        mixed_other_files: bool, previews: BTreeMap<u32, crate::brush_pack::PackBrush>,
    },
    RestoreBackup { token: u64, source_name: String, asset_count: usize, asset_bytes: u64, capacity: crate::paper_library::BrushAssetCapacity, mixed_other_files: bool, mode: crate::brush_pack::RestoreBackupMode },
    RestoreTiles { workspace_name: String, entries: Vec<crate::brush_pack::TileDiffEntry>, skipped_other_workspaces: bool },
    AboutBrush { id: u32 },
    ExportAbr { target: crate::brush_pack::BrushExportTarget, name: String, notes: Vec<String> },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportSheetBrushView { pub uid: PortableId, pub swatch_id: u32, pub label: String, pub icon: &'static str, pub selected: bool }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportSheetDestinationOption { pub label: String, pub destination: crate::brush_pack::ImportFileDestination, pub selected: bool, pub enabled: bool }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ImportSheetFileView {
    pub file_index: usize, pub source_name: String, pub unreadable_reason: Option<String>, pub dropped_refusal: Option<String>,
    pub notes: Vec<String>,
    pub destination_label: String, pub destination_options: Vec<ImportSheetDestinationOption>, pub brushes: Vec<ImportSheetBrushView>, pub all_selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RestoreTileRowView { pub set: SetKey, pub label: String, pub add: bool, pub checked: bool }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AboutBrushField { pub label: Arc<str>, pub value: String }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LibrarySetDestination {
    pub key: SetKey,
    pub tool: Tool,
    pub label: Arc<str>,
    pub own: bool,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LibraryToolDestination {
    pub tool: Tool,
    pub label: Arc<str>,
    pub icon: &'static str,
    pub kind: BrushKind,
    pub sets: Vec<LibrarySetDestination>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AddBrushesCandidate {
    pub id: u32,
    pub label: Arc<str>,
    pub icon: &'static str,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AddBrushesGroup {
    pub tool_label: Arc<str>,
    pub set_label: Arc<str>,
    pub heading: String,
    pub brushes: Vec<AddBrushesCandidate>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrushLibrarySheetView {
    DeleteSet {
        set: SetKey,
        set_label: Arc<str>,
        has_brushes: bool,
        expected_generation: u64,
        title: String,
        body: Arc<str>,
        delete_label: Arc<str>,
        move_label: Arc<str>,
        destination_label: Arc<str>,
        destination: Option<SetKey>,
        destination_name: String,
        destinations: Vec<LibrarySetDestination>,
        no_destination_reason: Option<Arc<str>>,
    },
    AddBrushes {
        destination: SetKey,
        title: Arc<str>,
        set_label: Arc<str>,
        accessible_title: String,
        query: String,
        search_placeholder: Arc<str>,
        groups: Vec<AddBrushesGroup>,
        selected_ids: Vec<u32>,
        selected_count: usize,
        confirm_label: String,
    },
    RestoreLayout {
        title: Arc<str>,
        body: Arc<str>,
        confirm_label: Arc<str>,
    },
    Import {
        title: Arc<str>, mixed_note: Option<Arc<str>>, capacity_error: Option<String>,
        files: Vec<ImportSheetFileView>, selected_count: usize, can_confirm: bool, confirm_label: String,
        destination_field_label: Arc<str>, select_all_label: Arc<str>, select_none_label: Arc<str>,
    },
    RestoreBackup {
        title: Arc<str>, body: Arc<str>, source_name: String, mode: crate::brush_pack::RestoreBackupMode,
        merge_label: Arc<str>, merge_detail: Arc<str>, replace_label: Arc<str>, replace_detail: Arc<str>,
        mixed_note: Option<Arc<str>>, capacity_error: Option<String>, can_confirm: bool, confirm_label: Arc<str>,
    },
    RestoreTiles {
        title: Arc<str>, body: String, rows: Vec<RestoreTileRowView>, skipped_note: Option<Arc<str>>,
        confirm_label: Arc<str>, can_confirm: bool,
    },
    AboutBrush { title: String, fields: Vec<AboutBrushField>, empty_note: Option<Arc<str>> },
    ExportAbr { target: crate::brush_pack::BrushExportTarget, title: Arc<str>, body: String, notes: Vec<String>, confirm_label: Arc<str> },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LibraryToolOption { pub tool: Tool, pub label: Arc<str>, pub icon: &'static str, pub kind: BrushKind, pub selected: bool, pub workspaces: Vec<String> }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LibrarySetRow {
    pub key: SetKey, pub tool: Tool, pub label: Arc<str>, pub icon: &'static str, pub count: usize,
    pub own: bool, pub hidden: bool, pub selected: bool, pub highlighted: bool, pub has_tile: bool,
    pub accessible_name: String, pub swipe_actions: Vec<BrushSwipeAction>,
    pub workspace_options: Vec<WorkspaceTileOption>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LibraryBrushRow {
    pub id: u32, pub set: SetKey, pub tool: Tool, pub label: Arc<str>, pub location: Option<String>,
    pub icon: &'static str, pub own: bool, pub hidden: bool, pub changed: bool, pub pinned: bool,
    pub active: bool, pub selected: bool, pub highlighted: bool, pub source_file: Option<String>,
    pub accessible_name: String, pub swipe_actions: Vec<BrushSwipeAction>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct WorkspaceTileOption {
    pub workspace_id: String, pub label: String, pub enabled: bool, pub added: bool, pub current: bool, pub action: Option<UiAction>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushLibraryView {
    pub eyebrow: Arc<str>, pub tool: Tool, pub tool_label: Arc<str>, pub tool_icon: &'static str,
    pub family: Option<BrushSetFamily>, pub anchored: bool,
    pub tools: Vec<LibraryToolOption>, pub source: LibrarySource, pub sets: Vec<LibrarySetRow>,
    pub set_title: Arc<str>, pub set_count: usize, pub set_own: bool, pub renaming_set: Option<SetKey>,
    pub set_name_check: Option<crate::BrushNameCheck>, pub brushes: Vec<LibraryBrushRow>,
    pub search_query: String, pub preview_size: BrushPreviewSize, pub show_hidden: bool,
    pub select_mode: bool, pub selected_ids: Vec<u32>, pub has_own_selected: bool, pub selected_count_label: String, pub can_undo: bool, pub can_redo: bool,
    pub undo_tooltip: String, pub redo_tooltip: String, pub active_brush_hidden: bool,
    pub share_preferred: bool,
    pub destinations: Vec<LibraryToolDestination>,
    pub sheet: Option<BrushLibrarySheetView>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BrushKindCounts([usize; 5]);

impl BrushKindCounts {
    fn slot(kind: BrushKind) -> usize {
        match kind {
            BrushKind::Draw => 0,
            BrushKind::Erase => 1,
            BrushKind::Blend => 2,
            BrushKind::Liquify => 3,
            BrushKind::Retouch => 4,
        }
    }

    pub fn record(&mut self, kind: BrushKind) {
        self.0[Self::slot(kind)] += 1;
    }

    pub fn is_empty(self) -> bool {
        self.total() == 0
    }

    pub fn total(self) -> usize {
        self.0.iter().sum()
    }

    pub fn mismatch(self, target_kind: BrushKind) -> usize {
        self.total() - self.0[Self::slot(target_kind)]
    }
}

fn lib_action(action: BrushLibraryAction) -> UiAction {
    UiAction::BrushLibrary { action }
}

fn kind_name(kind: BrushKind, loc: &Localizer) -> Arc<str> {
    match kind {
        BrushKind::Draw => loc.text(MessageId::TOOL_GROUP_DRAWING),
        BrushKind::Erase => library_tool_label(Tool::Eraser, loc),
        BrushKind::Blend => library_tool_label(Tool::Blend, loc),
        BrushKind::Liquify => library_tool_label(Tool::Liquify, loc),
        BrushKind::Retouch => library_tool_label(Tool::Clone, loc),
    }
}

pub fn kind_mismatch_reason_for_counts(counts: BrushKindCounts, target_tool: Tool, loc: &Localizer) -> Option<String> {
    let total = counts.total();
    let target_kind = BrushKind::of_tool(target_tool);
    let bad = counts.mismatch(target_kind);
    if bad == 0 { return None; }
    let tool_label = library_tool_label(target_tool, loc);
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("tool", tool_label.as_ref());
    if total == 1 {
        let expected = kind_name(target_kind, loc);
        args.set("kind", expected.as_ref());
        Some(loc.format(MessageId::BRUSH_LIBRARY_KIND_MISMATCH_ONE, &args))
    } else {
        args.set("bad", bad as i64);
        args.set("total", total as i64);
        Some(loc.format(MessageId::BRUSH_LIBRARY_KIND_MISMATCH_MANY, &args))
    }
}

pub fn kind_mismatch_reason(kinds: &[BrushKind], target_tool: Tool, loc: &Localizer) -> Option<String> {
    let mut counts = BrushKindCounts::default();
    for &kind in kinds { counts.record(kind); }
    kind_mismatch_reason_for_counts(counts, target_tool, loc)
}

pub(crate) fn layout_has_library_tool(layout: &crate::DockLayout, _resolved: Option<&ResolvedLibrary>, tool: Tool) -> bool {
    let target = library_tool(tool);
    layout.panels.iter().flat_map(|p| p.tiles()).any(|t| match t.control {
        crate::ToolbarControl::Command { command } => command.paint_tool().map(library_tool) == Some(target),
        crate::ToolbarControl::ToolSlot { slot } => slot.variants().iter().any(|v| v.command().paint_tool().map(library_tool) == Some(target)),
        _ => false,
    })
}

pub(crate) fn build_workspace_tile_options(
    set: SetKey,
    tool: Tool,
    resolved: Option<&ResolvedLibrary>,
    workspaces: &[(String, String, bool, &crate::DockLayout)],
    l: &Localizer,
) -> Vec<WorkspaceTileOption> {
    let tool_name = library_tool_label(tool, l);
    let control = crate::ToolbarControl::BrushSet { set };
    workspaces.iter().map(|(id, ws_name, current, layout)| {
        let has_tool = layout_has_library_tool(layout, resolved, tool);
        let has_tile = layout.panels.iter().flat_map(|p| p.tiles()).any(|t| t.control == control && t.library_added);
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("workspace", ws_name.as_str());
        args.set("tool", tool_name.as_ref());
        let (msg, enabled, added, action) = if has_tile && *current {
            (MessageId::BRUSH_LIBRARY_REMOVE_FROM_WORKSPACE, true, true, Some(lib_action(BrushLibraryAction::RemoveSetTile { set })))
        } else if has_tool {
            (MessageId::BRUSH_LIBRARY_ALREADY_IN_WORKSPACE, false, has_tile, None)
        } else if *current {
            (MessageId::BRUSH_LIBRARY_ADD_TO_WORKSPACE, true, false, Some(lib_action(BrushLibraryAction::AddSetTile { set })))
        } else {
            (MessageId::BRUSH_LIBRARY_OPEN_WORKSPACE_TO_ADD, false, has_tile, None)
        };
        WorkspaceTileOption { workspace_id: id.clone(), label: l.format(msg, &args), enabled, added, current: *current, action }
    }).collect()
}

pub(crate) fn build_destinations(tools: &ToolMemory, resolved: &ResolvedLibrary, show_hidden: bool, l: &Localizer) -> Vec<LibraryToolDestination> {
    LIBRARY_TOOLS.into_iter().map(|tool| {
        let sets = resolved.visible_sets_of(tool, show_hidden).into_iter().map(|key| LibrarySetDestination {
            key, tool, label: resolved.set_label(tools, key, l), own: key.is_own(), hidden: resolved.is_set_hidden(key),
        }).collect();
        LibraryToolDestination { tool, label: library_tool_label(tool, l), icon: library_tool_icon(tool), kind: BrushKind::of_tool(tool), sets }
    }).collect()
}

impl BrushLibraryView {
    pub fn active_set(&self) -> Option<SetKey> {
        match self.source {
            LibrarySource::Set { set, .. } => Some(set),
            LibrarySource::Recent | LibrarySource::Search { .. } => None,
        }
    }

    pub fn tool_picker_menu(&self) -> crate::ContextMenu {
        let items = self.tools.iter().map(|opt| {
            let mut item = crate::ContextMenuItem::command(opt.label.to_string(), lib_action(BrushLibraryAction::BrowseTool { tool: opt.tool }))
                .radio(opt.selected);
            item.icon = Some(Arc::from(opt.icon));
            if !opt.workspaces.is_empty() { item.hint = opt.workspaces.join(" · "); }
            item
        }).collect();
        crate::ContextMenu { title: self.eyebrow.to_string(), sections: vec![items] }
    }

    pub fn add_menu(&self, loc: &Localizer) -> crate::ContextMenu {
        let new_brush = crate::ContextMenuItem::command(
            loc.text(MessageId::BRUSH_LIBRARY_NEW_BRUSH_FROM_CURRENT).to_string(),
            lib_action(BrushLibraryAction::NewBrushFromCurrent),
        );
        let new_set = crate::ContextMenuItem::command(
            loc.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string(),
            lib_action(BrushLibraryAction::NewSet { tool: self.tool }),
        );
        let import = crate::ContextMenuItem::command(
            loc.text(MessageId::BRUSH_LIBRARY_IMPORT).to_string(),
            lib_action(BrushLibraryAction::RequestImport { destination: self.active_set() }),
        );
        crate::ContextMenu { title: self.eyebrow.to_string(), sections: vec![vec![new_brush, new_set], vec![import]] }
    }

    pub fn library_menu(&self, loc: &Localizer) -> crate::ContextMenu {
        let select = crate::ContextMenuItem::command(
            if self.select_mode { loc.text(MessageId::COMMON_DONE).to_string() } else { loc.text(MessageId::BRUSH_LIBRARY_SELECT).to_string() },
            lib_action(BrushLibraryAction::SetSelectMode { active: !self.select_mode }),
        );
        let preview_items = vec![
            crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_COMPACT_PREVIEWS).to_string(), lib_action(BrushLibraryAction::SetPreviewSize { size: BrushPreviewSize::Compact }))
                .radio(self.preview_size == BrushPreviewSize::Compact),
            crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_LARGE_PREVIEWS).to_string(), lib_action(BrushLibraryAction::SetPreviewSize { size: BrushPreviewSize::Large }))
                .radio(self.preview_size == BrushPreviewSize::Large),
        ];
        let preview_sub = crate::ContextMenuItem::submenu(&loc.text(MessageId::BRUSH_LIBRARY_PREVIEW_SIZE), vec![preview_items]);
        let mut show_hidden = crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_SHOW_HIDDEN).to_string(), lib_action(BrushLibraryAction::ToggleShowHidden));
        show_hidden.selected = Some(self.show_hidden);
        let backup = crate::ContextMenuItem::command(
            loc.text(MessageId::BRUSH_LIBRARY_EXPORT_BACKUP).to_string(),
            lib_action(BrushLibraryAction::RequestExport { target: crate::brush_pack::BrushExportTarget::LibraryBackup }),
        );
        let restore = crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_RESTORE_BUILTIN_LAYOUT).to_string(), lib_action(BrushLibraryAction::PromptRestoreLayout));
        crate::ContextMenu { title: self.eyebrow.to_string(), sections: vec![vec![select], vec![preview_sub, show_hidden], vec![backup, restore]] }
    }

    pub fn move_set_refusal_reason(&self, set: SetKey, target_tool: Tool, loc: &Localizer) -> Option<String> {
        let source_tool = self.destinations.iter().find(|t| t.sets.iter().any(|s| s.key == set)).map(|t| t.tool)?;
        kind_mismatch_reason(&[BrushKind::of_tool(source_tool)], target_tool, loc)
    }

    pub fn selected_kind_counts(&self, ids: &[u32]) -> BrushKindCounts {
        let mut counts = BrushKindCounts::default();
        if ids.is_empty() { return counts; }
        let wanted: HashSet<u32> = ids.iter().copied().collect();
        for row in &self.brushes {
            if wanted.contains(&row.id) {
                counts.record(BrushKind::of_tool(row.tool));
            }
        }
        counts
    }

    pub fn drop_refusal_for_counts(&self, counts: BrushKindCounts, destination: SetKey, loc: &Localizer) -> Option<String> {
        if counts.is_empty() { return None; }
        let target_tool = self.destinations.iter().find(|t| t.sets.iter().any(|s| s.key == destination)).map(|t| t.tool)?;
        kind_mismatch_reason_for_counts(counts, target_tool, loc)
    }

    pub fn drop_refusal_reason(&self, ids: &[u32], destination: SetKey, loc: &Localizer) -> Option<String> {
        self.drop_refusal_for_counts(self.selected_kind_counts(ids), destination, loc)
    }

    pub fn set_menu(&self, set: SetKey, loc: &Localizer) -> Option<crate::ContextMenu> {
        let index = self.sets.iter().position(|r| r.key == set)?;
        build_set_context_menu(&self.sets[index], index, self.sets.len(), &self.destinations, self.share_preferred, loc)
    }

    pub fn destination_submenu(&self, ids: &[u32], copy: bool, loc: &Localizer) -> crate::ContextMenuItem {
        let label = loc.text(if copy { MessageId::BRUSH_LIBRARY_COPY_TO } else { MessageId::BRUSH_LIBRARY_MOVE_TO });
        let counts = self.selected_kind_counts(ids);
        let shared_ids: Arc<[u32]> = Arc::from(ids);
        let single_source_set = (!copy && ids.len() == 1)
            .then(|| self.brushes.iter().find(|r| r.id == ids[0]).map(|r| r.set)).flatten();
        let tool_items: Vec<_> = self.destinations.iter().map(|tool_dest| {
            if let Some(reason) = kind_mismatch_reason_for_counts(counts, tool_dest.tool, loc) {
                let mut item = crate::ContextMenuItem::command(tool_dest.label.to_string(), lib_action(BrushLibraryAction::BrowseTool { tool: tool_dest.tool }));
                item.icon = Some(Arc::from(tool_dest.icon));
                item.enabled = false;
                item.hint = reason;
                item
            } else {
                let set_items: Vec<_> = tool_dest.sets.iter().map(|set_dest| {
                    let action = if copy {
                        lib_action(BrushLibraryAction::CopyBrushes { ids: Arc::clone(&shared_ids), destination: set_dest.key, index: None })
                    } else {
                        lib_action(BrushLibraryAction::MoveBrushes { ids: Arc::clone(&shared_ids), destination: set_dest.key, index: None })
                    };
                    let mut item = crate::ContextMenuItem::command(set_dest.label.to_string(), action);
                    if single_source_set == Some(set_dest.key) { item.enabled = false; }
                    item
                }).collect();
                let mut sub = crate::ContextMenuItem::submenu(&tool_dest.label, vec![set_items]);
                sub.icon = Some(Arc::from(tool_dest.icon));
                sub
            }
        }).collect();
        crate::ContextMenuItem::submenu(&label, vec![tool_items])
    }

    pub fn brush_menu(&self, id: u32, loc: &Localizer) -> Option<crate::ContextMenu> {
        let index = self.brushes.iter().position(|r| r.id == id)?;
        let row = &self.brushes[index];
        let in_set = self.active_set();
        let target_ids: Vec<u32> = if row.selected && self.selected_ids.len() > 1 { self.selected_ids.clone() } else { vec![id] };
        let multi = target_ids.len() > 1;
        let mut sections = Vec::new();
        let mut top = vec![crate::ContextMenuItem::command(crate::CommandId::EditBrush.localized_label(loc).to_string(), lib_action(BrushLibraryAction::OpenBrush { id }))];
        if in_set.is_none() {
            top.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_SHOW_IN_SET).to_string(), lib_action(BrushLibraryAction::ShowInLibrary { id })));
        }
        sections.push(top);

        let mut org = Vec::new();
        if !multi {
            org.push(crate::ContextMenuItem::command(
                loc.text(MessageId::BRUSH_MENU_DUPLICATE).to_string(),
                UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action: crate::brush_settings::BrushMenuAction::Duplicate } },
            ));
            if row.own {
                org.push(crate::ContextMenuItem::command(
                    loc.text(MessageId::BRUSH_MENU_RENAME).to_string(),
                    UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action: crate::brush_settings::BrushMenuAction::Rename } },
                ));
            }
        }
        org.push(self.destination_submenu(&target_ids, false, loc));
        org.push(self.destination_submenu(&target_ids, true, loc));
        if let Some(set) = in_set {
            let mut up = crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_MOVE_UP).to_string(), lib_action(BrushLibraryAction::StepBrushes { ids: target_ids.clone(), set, delta: -1 }));
            up.enabled = index > 0;
            let mut down = crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_MOVE_DOWN).to_string(), lib_action(BrushLibraryAction::StepBrushes { ids: target_ids.clone(), set, delta: 1 }));
            down.enabled = index + 1 < self.brushes.len();
            org.push(up);
            org.push(down);
        }
        if !multi {
            org.push(crate::ContextMenuItem::command(
                loc.text(if row.pinned { MessageId::BRUSH_LIBRARY_UNPIN } else { MessageId::BRUSH_LIBRARY_PIN }).to_string(),
                lib_action(if row.pinned { BrushLibraryAction::UnpinBrush { id } } else { BrushLibraryAction::PinBrush { id } }),
            ));
        }
        sections.push(org);

        let transfer = if multi {
            let msg = if self.share_preferred { MessageId::BRUSH_LIBRARY_SHARE_SELECTED } else { MessageId::BRUSH_LIBRARY_EXPORT_SELECTED };
            let target = crate::brush_pack::BrushExportTarget::Brushes { ids: target_ids.clone(), name: self.set_title.to_string() };
            vec![
                crate::ContextMenuItem::command(loc.text(msg).to_string(), lib_action(BrushLibraryAction::RequestExport { target: target.clone() })),
                export_other_apps_menu(target, true, loc, std::convert::identity),
            ]
        } else {
            let msg = if self.share_preferred { MessageId::BRUSH_LIBRARY_SHARE_BRUSH } else { MessageId::BRUSH_LIBRARY_EXPORT_BRUSH };
            let target = crate::brush_pack::BrushExportTarget::Brush { id };
            vec![
                crate::ContextMenuItem::command(loc.text(msg).to_string(), lib_action(BrushLibraryAction::RequestExport { target: target.clone() })),
                export_other_apps_menu(target, true, loc, std::convert::identity),
                crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_ABOUT).to_string(), lib_action(BrushLibraryAction::OpenAboutBrush { id })),
            ]
        };
        sections.push(transfer);

        let mut vis = Vec::new();
        if !multi && !self.select_mode {
            vis.push(crate::ContextMenuItem::command(
                loc.text(MessageId::BRUSH_LIBRARY_SELECT).to_string(),
                lib_action(BrushLibraryAction::EnterSelectWith { id }),
            ));
        }
        if multi {
            let wanted: HashSet<u32> = target_ids.iter().copied().collect();
            let own_selected: Vec<u32> = self.brushes.iter().filter(|r| r.own && wanted.contains(&r.id)).map(|r| r.id).collect();
            if !own_selected.is_empty() {
                vis.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_MENU_DELETE).to_string(), lib_action(BrushLibraryAction::DeleteBrushes { ids: own_selected })));
            }
            vis.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_HIDE).to_string(), lib_action(BrushLibraryAction::HideBrushes { ids: target_ids })));
        } else {
            if row.changed {
                vis.push(crate::ContextMenuItem::command(
                    loc.text(MessageId::BRUSH_SETTINGS_RESET).to_string(),
                    UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action: crate::brush_settings::BrushMenuAction::Reset } },
                ));
            }
            if row.hidden {
                vis.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_SHOW_AGAIN).to_string(), lib_action(BrushLibraryAction::ShowBrush { id })));
            } else {
                vis.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_HIDE).to_string(), lib_action(BrushLibraryAction::HideBrushes { ids: vec![id] })));
            }
            if row.own {
                vis.push(crate::ContextMenuItem::command(
                    loc.text(MessageId::BRUSH_MENU_DELETE).to_string(),
                    UiAction::BrushSettings { action: crate::BrushSettingsAction::Menu { id, action: crate::brush_settings::BrushMenuAction::Delete } },
                ));
            }
        }
        if !vis.is_empty() { sections.push(vis); }
        Some(crate::ContextMenu { title: row.label.to_string(), sections })
    }
}

pub(crate) fn export_other_apps_menu(
    target: crate::brush_pack::BrushExportTarget,
    enabled: bool,
    loc: &Localizer,
    wrap: impl FnOnce(UiAction) -> UiAction,
) -> crate::ContextMenuItem {
    let mut abr = crate::ContextMenuItem::command(
        loc.text(MessageId::BRUSH_LIBRARY_EXPORT_PHOTOSHOP_ABR).to_string(),
        wrap(lib_action(BrushLibraryAction::PromptExportAbr { target })),
    );
    abr.enabled = enabled;
    crate::ContextMenuItem::submenu(&loc.text(MessageId::BRUSH_LIBRARY_EXPORT_OTHER_APPS), vec![vec![abr]])
}

pub(crate) fn build_set_context_menu(
    row: &LibrarySetRow,
    index: usize,
    total: usize,
    destinations: &[LibraryToolDestination],
    share_preferred: bool,
    loc: &Localizer,
) -> Option<crate::ContextMenu> {
    let set = row.key;
    let source_kind = BrushKind::of_tool(row.tool);
    let mut sections = Vec::new();
    let mut top = Vec::new();
    if row.own {
        top.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_MENU_RENAME).to_string(), lib_action(BrushLibraryAction::BeginRenameSet { set })));
    }
    top.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_DUPLICATE_SET).to_string(), lib_action(BrushLibraryAction::DuplicateSet { set })));
    sections.push(top);

    let mut org = Vec::new();
    let tool_items: Vec<_> = destinations.iter().map(|dest| {
        let mut item = crate::ContextMenuItem::command(dest.label.to_string(), lib_action(BrushLibraryAction::MoveSet { set, tool: dest.tool }))
            .radio(dest.tool == row.tool);
        item.icon = Some(Arc::from(dest.icon));
        if dest.tool == row.tool { item.enabled = false; }
        else if let Some(reason) = kind_mismatch_reason(&[source_kind], dest.tool, loc) {
            item.enabled = false;
            item.hint = reason;
        }
        item
    }).collect();
    org.push(crate::ContextMenuItem::submenu(&loc.text(MessageId::BRUSH_LIBRARY_MOVE_TO_TOOL), vec![tool_items]));
    if !row.workspace_options.is_empty() {
        let ws_items: Vec<_> = row.workspace_options.iter().map(|opt| {
            let mut item = crate::ContextMenuItem::command(opt.label.clone(), opt.action.clone().unwrap_or_else(|| lib_action(BrushLibraryAction::SelectSet { set })));
            item.enabled = opt.enabled;
            item
        }).collect();
        org.push(crate::ContextMenuItem::submenu(&loc.text(MessageId::BRUSH_LIBRARY_SHOW_IN_WORKSPACE), vec![ws_items]));
    }
    if total > 1 {
        let mut up = crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_MOVE_UP).to_string(), lib_action(BrushLibraryAction::StepSet { set, delta: -1 }));
        up.enabled = index > 0;
        let mut down = crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_MOVE_DOWN).to_string(), lib_action(BrushLibraryAction::StepSet { set, delta: 1 }));
        down.enabled = index + 1 < total;
        org.push(up);
        org.push(down);
    }
    sections.push(org);

    let export_msg = if share_preferred { MessageId::BRUSH_LIBRARY_SHARE_SET } else { MessageId::BRUSH_LIBRARY_EXPORT_SET };
    let export_target = crate::brush_pack::BrushExportTarget::Set { set };
    sections.push(vec![
        crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_IMPORT_INTO_SET).to_string(), lib_action(BrushLibraryAction::RequestImport { destination: Some(set) })),
        crate::ContextMenuItem::command(loc.text(export_msg).to_string(), lib_action(BrushLibraryAction::RequestExport { target: export_target.clone() })),
        export_other_apps_menu(export_target, row.count > 0, loc, std::convert::identity),
    ]);

    let mut vis = Vec::new();
    if row.hidden {
        vis.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_SHOW_AGAIN).to_string(), lib_action(BrushLibraryAction::ShowSet { set })));
    } else if !row.own {
        vis.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_HIDE_SET).to_string(), lib_action(BrushLibraryAction::HideSet { set })));
    }
    if row.own {
        vis.push(crate::ContextMenuItem::command(loc.text(MessageId::BRUSH_LIBRARY_DELETE_SET).to_string(), lib_action(BrushLibraryAction::PromptDeleteSet { set })));
    }
    if !vis.is_empty() { sections.push(vis); }
    Some(crate::ContextMenu { title: row.label.to_string(), sections })
}

fn dedup_ids(ids: &[u32]) -> Vec<u32> {
    let mut seen = HashSet::with_capacity(ids.len());
    let mut out = Vec::with_capacity(ids.len());
    for &id in ids { if seen.insert(id) { out.push(id); } }
    out
}

fn permute_slots(full: &mut [SetKey], slots: &[usize], set: SetKey, to_index: usize) -> Result<Vec<SetKey>, String> {
    let mut items: Vec<SetKey> = slots.iter().map(|&i| full[i]).collect();
    let from = items.iter().position(|&e| e == set).ok_or("Unknown brush set")?;
    let target = to_index.min(items.len().saturating_sub(1));
    if from == target { return Ok(Vec::new()); }
    items.remove(from);
    items.insert(target, set);
    let mut displaced = Vec::new();
    for (&slot, item) in slots.iter().zip(items) {
        if full[slot] != item {
            displaced.push(item);
            full[slot] = item;
        }
    }
    Ok(displaced)
}

impl ToolMemory {
    pub fn record_recent(&mut self, id: u32) -> bool {
        if !self.exists(id) { return false; }
        let before = self.recent.clone();
        self.recent.retain(|&e| e != id);
        self.recent.insert(0, id);
        self.recent.truncate(MAX_RECENT_BRUSHES);
        self.recent != before
    }
    pub fn own_brush_uid(&self, id: u32) -> Option<PortableId> { self.brushes.get(&id).and_then(|o| o.uid) }
    pub fn own_set_uid(&self, id: u32) -> Option<PortableId> { self.sets.get(&id).and_then(|s| s.uid) }
    pub fn has_own_brush(&self, id: u32) -> bool { self.brushes.contains_key(&id) }
    pub fn has_own_set(&self, id: u32) -> bool { self.sets.contains_key(&id) }
    pub fn ensure_brush_uid(&mut self, id: u32) -> Option<PortableId> { Some(*self.brushes.get_mut(&id)?.uid.get_or_insert_with(PortableId::random)) }
    pub fn ensure_set_uid(&mut self, id: u32) -> Option<PortableId> { Some(*self.sets.get_mut(&id)?.uid.get_or_insert_with(PortableId::random)) }
    pub fn own_brush_uids(&self) -> impl Iterator<Item = (u32, PortableId)> + '_ {
        self.brushes.iter().filter_map(|(&id, o)| o.uid.map(|uid| (id, uid)))
    }
    pub fn own_set_uids(&self) -> impl Iterator<Item = (u32, PortableId)> + '_ {
        self.sets.iter().filter_map(|(&id, s)| s.uid.map(|uid| (id, uid)))
    }

    pub fn brush_for_set_in(&self, resolved: &ResolvedLibrary, set: SetKey) -> Option<u32> {
        if resolved.is_set_hidden(set) { return None; }
        let members = resolved.visible_brushes_of(set, false);
        if members.is_empty() { return None; }
        if let Some(&r) = self.remembered_sets.get(&set) && members.contains(&r) { return Some(r); }
        if let SetKey::Builtin(group) = set {
            let legacy = self.group(group);
            if members.contains(&legacy) { return Some(legacy); }
        }
        members.first().copied()
    }

    pub fn resolve_set_activation_in(&self, resolved: &ResolvedLibrary, set: SetKey, l: &Localizer) -> Option<(u32, SetKey, Option<String>)> {
        if let Some(brush) = self.brush_for_set_in(resolved, set) { return Some((brush, set, None)); }
        let tool = resolved.tool_of_set(set).or_else(|| match set {
            SetKey::Builtin(g) => Some(library_tool(g.tool())),
            SetKey::Own(_) => None,
        })?;
        let fallback_set = resolved.first_visible_set_of(tool)?;
        let fallback_brush = self.brush_for_set_in(resolved, fallback_set)?;
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("set", resolved.set_label(self, set, l).to_string());
        args.set("fallback", resolved.set_label(self, fallback_set, l).to_string());
        Some((fallback_brush, fallback_set, Some(l.format(MessageId::BRUSH_LIBRARY_TILE_FALLBACK, &args))))
    }

    fn free_set_name(&self, stem: &str, tool: Tool, l: &Localizer) -> String {
        let check = ResolvedLibrary::of(self).set_name_check(self, None, tool, l);
        let short: String = stem.chars().take(SET_NAME_LIMIT - 8).collect();
        crate::customization::unused_name(stem, |n| crate::color::numbered_name(l, &short, n), |name| check.error(name).is_none())
    }

    pub fn clear_recent(&mut self, id: u32) -> bool {
        let before = (self.recent.len(), self.pins.len());
        self.recent.retain(|&e| e != id);
        self.pins.retain(|&e| e != id);
        (self.recent.len(), self.pins.len()) != before
    }

    pub(crate) fn write_family_layout(&mut self, family: BrushSetFamily, list: Vec<SetKey>) {
        let defaults: Vec<SetKey> = family.default_builtins().iter().copied().map(SetKey::Builtin).collect();
        let has_legacy = family.tools().iter().any(|t| self.layouts.contains_key(t));
        if !has_legacy && list == defaults {
            self.family_layouts.remove(&family);
        } else {
            self.family_layouts.insert(family, list);
        }
    }

    pub(crate) fn assign_builtin_tool_membership(&mut self, group: ToolGroup, target_tool: Tool) {
        let target_tool = library_tool(target_tool);
        let set = SetKey::Builtin(group);
        let home = library_tool(group.tool());
        let moved_family = BrushSetFamily::of_tool(target_tool);
        for list in self.layouts.values_mut() {
            list.retain(|&e| e != set);
        }
        if target_tool != home {
            self.layouts.entry(target_tool).or_default().push(set);
        }
        self.layouts.retain(|&tool, list| {
            if list.is_empty() { return false; }
            if moved_family.is_some() && BrushSetFamily::of_tool(tool) == moved_family {
                list.iter().any(|key| matches!(*key, SetKey::Builtin(g) if library_tool(g.tool()) != tool))
            } else {
                true
            }
        });
    }

    pub fn new_set(&mut self, tool: Tool, l: &Localizer) -> Result<SetKey, String> {
        let tool = library_tool(tool);
        let name = self.free_set_name(&l.text(MessageId::BRUSH_LIBRARY_NEW_SET), tool, l);
        let id = self.alloc_set_id()?;
        let key = SetKey::Own(id);
        self.sets.insert(id, OwnSet { id, tool, name, origin: None, uid: None, generation: 0 });
        if let Some(family) = BrushSetFamily::of_tool(tool) {
            if let Some(order) = self.family_layouts.get_mut(&family) {
                order.push(key);
            }
        } else if let Some(order) = self.layouts.get_mut(&tool) {
            order.push(key);
        }
        self.members.insert(key, Vec::new());
        Ok(key)
    }

    pub fn rename_set(&mut self, set: SetKey, name: &str, l: &Localizer) -> Result<(), String> {
        let SetKey::Own(id) = set else { return Err("Built-in brush sets keep their name".into()); };
        let tool = self.sets.get(&id).ok_or("Unknown brush set")?.tool;
        let trimmed = name.trim();
        if let Some(err) = ResolvedLibrary::of(self).set_name_check(self, Some(set), tool, l).error(trimmed) {
            return Err(err.to_owned());
        }
        if let Some(own) = self.sets.get_mut(&id) { own.name = trimmed.into(); }
        Ok(())
    }

    pub fn duplicate_set(&mut self, set: SetKey, l: &Localizer) -> Result<SetKey, String> {
        let resolved = ResolvedLibrary::of(self);
        let tool = resolved.tool_of_set(set).ok_or("Unknown brush set")?;
        let origin = match set { SetKey::Builtin(g) => Some(g), SetKey::Own(id) => self.sets.get(&id).and_then(|s| s.origin) };
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", resolved.set_label(self, set, l).chars().take(SET_NAME_LIMIT - 5).collect::<String>());
        let stem: String = l.format(MessageId::WORKSPACE_COPY_NAME, &args).chars().take(SET_NAME_LIMIT).collect();
        let name = self.free_set_name(&stem, tool, l);
        let id = self.alloc_set_id()?;
        let new_key = SetKey::Own(id);
        self.sets.insert(id, OwnSet { id, tool, name, origin, uid: None, generation: 0 });
        if let Some(family) = BrushSetFamily::of_tool(tool) {
            let mut order = resolved.sets_of_family(family).to_vec();
            let insert_at = order.iter().position(|&e| e == set).map_or(order.len(), |i| i + 1);
            order.insert(insert_at, new_key);
            self.write_family_layout(family, order);
        } else {
            let mut order = resolved.sets_of(tool).to_vec();
            let insert_at = order.iter().position(|&e| e == set).map_or(order.len(), |i| i + 1);
            order.insert(insert_at, new_key);
            self.layouts.insert(tool, order);
        }
        self.members.insert(new_key, Vec::new());
        let mut copied = Vec::new();
        for brush_id in resolved.brushes_of(set).to_vec() {
            copied.push(self.duplicate_into_set(brush_id, new_key, None, l)?);
        }
        self.members.insert(new_key, copied);
        Ok(new_key)
    }

    pub fn delete_set(&mut self, set: SetKey, mode: DeleteSetMode, l: &Localizer) -> Result<Vec<u32>, String> {
        let SetKey::Own(id) = set else { return Err("Built-in brush sets cannot be deleted".into()); };
        let resolved = ResolvedLibrary::of(self);
        let source_tool = resolved.tool_of_set(set).ok_or("Unknown brush set")?;
        let members = resolved.brushes_of(set).to_vec();
        let mut deleted_own = Vec::new();
        match mode {
            DeleteSetMode::DeleteOwnReturnBuiltins => {
                for brush_id in members {
                    if self.brushes.contains_key(&brush_id) {
                        let base = self.base_id(brush_id);
                        self.delete_into(brush_id, base);
                        deleted_own.push(brush_id);
                    } else {
                        let home = SetKey::Builtin(tools::group(brush_id));
                        if let Some(list) = self.members.get_mut(&home) && !list.contains(&brush_id) { list.push(brush_id); }
                    }
                }
            }
            DeleteSetMode::MoveTo { destination } => {
                if destination == set { return Err("Choose another brush set".into()); }
                if !members.is_empty() {
                    resolved.check_brushes_destination(self, &members, destination, true, l)?;
                } else if resolved.tool_of_set(destination).is_none_or(|t| BrushKind::of_tool(t) != BrushKind::of_tool(source_tool)) {
                    return Err("Choose a compatible brush set".into());
                }
                let mut dest = resolved.brushes_of(destination).to_vec();
                let moved = !members.is_empty();
                for brush_id in members {
                    if !dest.contains(&brush_id) { dest.push(brush_id); }
                }
                self.members.insert(destination, dest);
                if moved { self.bump_set_generation(destination); }
            }
        }
        if let Some(removed) = self.sets.remove(&id) {
            self.record_set_tombstone(id, removed.uid);
        }
        self.members.remove(&set);
        self.hidden_sets.remove(&set);
        self.remembered_sets.remove(&set);
        for order in self.layouts.values_mut() { order.retain(|&e| e != set); }
        for order in self.family_layouts.values_mut() { order.retain(|&e| e != set); }
        self.reconcile_remembered();
        Ok(deleted_own)
    }

    pub fn move_set(&mut self, set: SetKey, target_tool: Tool, l: &Localizer) -> Result<bool, String> {
        let target_tool = library_tool(target_tool);
        let resolved = ResolvedLibrary::of(self);
        resolved.check_set_destination(self, set, target_tool, l)?;
        let source_tool = resolved.tool_of_set(set).ok_or("Unknown brush set")?;
        if source_tool == target_tool { return Ok(false); }
        match set {
            SetKey::Own(id) => {
                if let Some(own) = self.sets.get_mut(&id) { own.tool = target_tool; }
                for list in self.layouts.values_mut() { list.retain(|&e| e != set); }
                self.layouts.retain(|_, list| !list.is_empty());
            }
            SetKey::Builtin(group) => {
                self.assign_builtin_tool_membership(group, target_tool);
            }
        }
        if let Some(family) = BrushSetFamily::of_tool(target_tool) {
            let mut order = resolved.sets_of_family(family).to_vec();
            order.retain(|&e| e != set);
            let insert_at = order.iter().rposition(|&e| resolved.tool_of_set(e) == Some(target_tool))
                .map_or(order.len(), |i| i + 1);
            order.insert(insert_at, set);
            self.write_family_layout(family, order);
        } else {
            let mut src = resolved.sets_of(source_tool).to_vec();
            src.retain(|&e| e != set);
            self.layouts.insert(source_tool, src);
            let mut dst = resolved.sets_of(target_tool).to_vec();
            if !dst.contains(&set) { dst.push(set); }
            self.layouts.insert(target_tool, dst);
        }
        self.reconcile_remembered();
        Ok(true)
    }

    pub fn reorder_set(&mut self, set: SetKey, to_index: usize) -> Result<bool, String> {
        Ok(!self.reorder_set_scoped_displaced(set, to_index, None, true)?.is_empty())
    }

    pub(crate) fn reorder_set_scoped_displaced(
        &mut self,
        set: SetKey,
        to_index: usize,
        family: Option<BrushSetFamily>,
        include_hidden: bool,
    ) -> Result<Vec<SetKey>, String> {
        let resolved = ResolvedLibrary::of(self);
        let tool = resolved.tool_of_set(set).ok_or("Unknown brush set")?;
        if let Some(set_family) = BrushSetFamily::of_tool(tool) {
            let mut full = resolved.sets_of_family(set_family).to_vec();
            let family_wide = family == Some(set_family);
            let slots: Vec<usize> = full.iter().enumerate()
                .filter(|(_, key)| {
                    (family_wide || resolved.tool_of_set(**key) == Some(tool))
                        && (include_hidden || !resolved.is_set_hidden(**key) || **key == set)
                })
                .map(|(i, _)| i)
                .collect();
            let displaced = permute_slots(&mut full, &slots, set, to_index)?;
            if !displaced.is_empty() {
                self.write_family_layout(set_family, full);
            }
            return Ok(displaced);
        }
        let mut full = resolved.sets_of(tool).to_vec();
        let slots: Vec<usize> = full.iter().enumerate()
            .filter(|(_, key)| include_hidden || !resolved.is_set_hidden(**key) || **key == set)
            .map(|(i, _)| i)
            .collect();
        let displaced = permute_slots(&mut full, &slots, set, to_index)?;
        if !displaced.is_empty() {
            self.layouts.insert(tool, full);
        }
        Ok(displaced)
    }

    pub fn step_set(&mut self, set: SetKey, delta: i32) -> Result<bool, String> {
        Ok(!self.step_set_scoped_displaced(set, delta, None, true)?.is_empty())
    }

    pub(crate) fn step_set_scoped_displaced(
        &mut self,
        set: SetKey,
        delta: i32,
        family: Option<BrushSetFamily>,
        include_hidden: bool,
    ) -> Result<Vec<SetKey>, String> {
        let resolved = ResolvedLibrary::of(self);
        let tool = resolved.tool_of_set(set).ok_or("Unknown brush set")?;
        let order: Vec<SetKey> = match family.filter(|f| BrushSetFamily::of_tool(tool) == Some(*f)) {
            Some(f) => resolved.visible_sets_of_family(f, include_hidden),
            None => resolved.visible_sets_of(tool, include_hidden),
        };
        let from = order.iter().position(|&e| e == set).ok_or("Unknown brush set")?;
        let target = (from as isize + delta as isize).clamp(0, order.len().saturating_sub(1) as isize) as usize;
        self.reorder_set_scoped_displaced(set, target, family, include_hidden)
    }

    pub fn set_hidden_set(&mut self, set: SetKey, hidden: bool) -> Result<bool, String> {
        if ResolvedLibrary::of(self).tool_of_set(set).is_none() { return Err("Unknown brush set".into()); }
        Ok(if hidden { self.hidden_sets.insert(set) } else { self.hidden_sets.remove(&set) })
    }

    pub fn move_brushes(&mut self, ids: &[u32], destination: SetKey, index: Option<usize>, l: &Localizer) -> Result<bool, String> {
        let resolved = ResolvedLibrary::of(self);
        let unique = dedup_ids(ids);
        let moving: HashSet<u32> = unique.iter().copied().collect();
        resolved.check_brushes_destination(self, &unique, destination, true, l)?;
        let sources: BTreeSet<SetKey> = unique.iter().filter_map(|&id| resolved.set_of(id)).collect();
        let before_dest = resolved.brushes_of(destination).to_vec();
        for src in &sources {
            if *src != destination {
                let mut list = resolved.brushes_of(*src).to_vec();
                list.retain(|id| !moving.contains(id));
                self.members.insert(*src, list);
                self.bump_set_generation(*src);
            }
        }
        let mut dest = before_dest.clone();
        let insert_at = index.map_or(dest.len(), |i| i.min(dest.len()));
        let removed = dest.iter().take(insert_at).filter(|id| moving.contains(id)).count();
        dest.retain(|id| !moving.contains(id));
        let final_at = insert_at.saturating_sub(removed).min(dest.len());
        for (i, &id) in unique.iter().enumerate() {
            dest.insert(final_at + i, id);
        }
        let changed = dest != before_dest || unique.iter().any(|&id| resolved.set_of(id) != Some(destination));
        self.members.insert(destination, dest);
        if changed { self.bump_set_generation(destination); }
        self.reconcile_remembered();
        Ok(changed)
    }

    pub fn copy_brushes(&mut self, ids: &[u32], destination: SetKey, index: Option<usize>, l: &Localizer) -> Result<Vec<u32>, String> {
        let resolved = ResolvedLibrary::of(self);
        let unique = dedup_ids(ids);
        resolved.check_brushes_destination(self, &unique, destination, false, l)?;
        let mut dest = resolved.brushes_of(destination).to_vec();
        let insert_at = index.map_or(dest.len(), |i| i.min(dest.len()));
        self.members.insert(destination, dest.clone());
        let mut created = Vec::with_capacity(unique.len());
        for &src in &unique { created.push(self.duplicate_into_set(src, destination, None, l)?); }
        for (i, &copy) in created.iter().enumerate() { dest.insert(insert_at + i, copy); }
        self.members.insert(destination, dest);
        Ok(created)
    }

    pub fn reorder_brush(&mut self, id: u32, set: SetKey, to_index: usize) -> Result<bool, String> {
        let resolved = ResolvedLibrary::of(self);
        if resolved.set_of(id) != Some(set) { return Err("Brush is not in that set".into()); }
        let mut list = resolved.brushes_of(set).to_vec();
        let from = list.iter().position(|&e| e == id).ok_or("Brush is not in that set")?;
        let target = to_index.min(list.len().saturating_sub(1));
        if from == target { return Ok(false); }
        list.remove(from);
        list.insert(target, id);
        self.members.insert(set, list);
        self.bump_set_generation(set);
        Ok(true)
    }

    pub fn step_brushes(&mut self, ids: &[u32], set: SetKey, delta: i32) -> Result<bool, String> {
        let mut list = ResolvedLibrary::of(self).brushes_of(set).to_vec();
        let sel: BTreeSet<u32> = ids.iter().copied().filter(|id| list.contains(id)).collect();
        if sel.is_empty() || delta == 0 { return Ok(false); }
        let before = list.clone();
        if delta < 0 {
            for i in 1..list.len() { if sel.contains(&list[i]) && !sel.contains(&list[i - 1]) { list.swap(i - 1, i); } }
        } else {
            for i in (0..list.len().saturating_sub(1)).rev() { if sel.contains(&list[i]) && !sel.contains(&list[i + 1]) { list.swap(i, i + 1); } }
        }
        if list == before { return Ok(false); }
        self.members.insert(set, list);
        self.bump_set_generation(set);
        Ok(true)
    }

    pub fn set_hidden_brushes(&mut self, ids: &[u32], hidden: bool) -> Result<bool, String> {
        if ids.is_empty() { return Err("Choose at least one brush".into()); }
        if ids.iter().any(|&id| !self.exists(id)) { return Err("Unknown brush".into()); }
        let mut changed = false;
        for &id in ids {
            if if hidden { self.hidden_brushes.insert(id) } else { self.hidden_brushes.remove(&id) } {
                changed = true;
            }
        }
        Ok(changed)
    }

    pub fn set_pin(&mut self, id: u32, pinned: bool) -> Result<bool, String> {
        if !self.exists(id) { return Err("Unknown brush".into()); }
        let changed = if pinned {
            if self.pins.contains(&id) { false } else { self.pins.push(id); true }
        } else {
            let before = self.pins.len();
            self.pins.retain(|&e| e != id);
            self.pins.len() != before
        };
        Ok(changed)
    }

    pub fn restore_builtin_layout(&mut self) -> bool {
        let before_resolved = ResolvedLibrary::of(self);
        let snap = (self.layouts.clone(), self.family_layouts.clone(), self.members.clone(), self.hidden_sets.clone(), self.hidden_brushes.clone());
        self.hidden_sets.retain(|s| s.is_own());
        self.hidden_brushes.retain(|&id| id >= OWN_BRUSH_FIRST);
        self.layouts.clear();
        self.family_layouts.clear();
        for family in BrushSetFamily::ALL {
            let defaults: Vec<_> = family.default_builtins().iter().copied().map(SetKey::Builtin).collect();
            let order = restore_with_anchors(before_resolved.sets_of_family(family), &defaults, |s| s.is_own());
            if order != defaults { self.family_layouts.insert(family, order); }
        }
        let eraser_defaults: Vec<_> = ToolGroup::ALL.into_iter().filter(|g| library_tool(g.tool()) == Tool::Eraser).map(SetKey::Builtin).collect();
        let eraser_order = restore_with_anchors(before_resolved.sets_of(Tool::Eraser), &eraser_defaults, |s| s.is_own());
        if eraser_order != eraser_defaults { self.layouts.insert(Tool::Eraser, eraser_order); }
        let mut next_members = BTreeMap::new();
        for group in ToolGroup::ALL {
            let set = SetKey::Builtin(group);
            let defaults: Vec<_> = tools::group_presets(group).collect();
            let order = restore_with_anchors(before_resolved.brushes_of(set), &defaults, |id| self.brushes.contains_key(&id));
            if order != defaults { next_members.insert(set, order); }
        }
        let own_ids: Vec<u32> = self.sets.keys().copied().collect();
        for own_id in own_ids {
            let set = SetKey::Own(own_id);
            let before_list = before_resolved.brushes_of(set);
            let after_list: Vec<u32> = before_list.iter().copied().filter(|id| self.brushes.contains_key(id)).collect();
            if after_list != before_list { self.bump_set_generation(set); }
            next_members.insert(set, after_list);
        }
        self.members = next_members;
        self.reconcile_remembered();
        (&self.layouts, &self.family_layouts, &self.members, &self.hidden_sets, &self.hidden_brushes) != (&snap.0, &snap.1, &snap.2, &snap.3, &snap.4)
    }

    pub(crate) fn reconcile_remembered(&mut self) {
        let resolved = ResolvedLibrary::of(self);
        let mut tools_map = std::mem::take(&mut self.tools);
        tools_map.retain(|&t, &mut id| self.resolved_operation_tool_in(&resolved, id) == Ok(t) || resolved.resolved_tool_of(id) == Some(t));
        self.tools = tools_map;
        self.groups.retain(|&g, &mut id| resolved.set_of(id) == Some(SetKey::Builtin(g)));
        self.remembered_sets.retain(|&s, &mut id| resolved.set_of(id) == Some(s));
        self.drawing = self.drawing.filter(|&id| self.resolved_operation_tool_in(&resolved, id).is_ok_and(tools::is_drawing));
        self.sculpt = self.sculpt.filter(|&id| self.resolved_operation_tool_in(&resolved, id).is_ok_and(tools::is_sculpt));
    }
}

fn restore_with_anchors<T: Copy + Eq>(before: &[T], defaults: &[T], is_own: impl Fn(T) -> bool) -> Vec<T> {
    let mut leading = Vec::new();
    let mut after: Vec<Vec<T>> = vec![Vec::new(); defaults.len()];
    let mut last = None;
    for &item in before {
        if let Some(idx) = defaults.iter().position(|&d| d == item) { last = Some(idx); }
        else if is_own(item) { if let Some(idx) = last { after[idx].push(item); } else { leading.push(item); } }
    }
    let mut out = Vec::with_capacity(defaults.len() + leading.len());
    if last.is_some() { out.extend(leading.iter().copied()); }
    for (idx, &item) in defaults.iter().enumerate() {
        out.push(item);
        out.extend(after[idx].iter().copied());
    }
    if last.is_none() { out.extend(leading); }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BrushFace { pub label: String, pub icon: &'static str, pub base: u32, pub tool: Tool, pub set: SetKey }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SetFace { pub label: String, pub icon: &'static str, pub fallback_reason: Option<String> }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LibraryFaces {
    pub revision: u64,
    pub active_set: Option<SetKey>,
    pub resolved: ResolvedLibrary,
    pub brushes: BTreeMap<u32, BrushFace>,
    pub deleted_bases: BTreeMap<u32, u32>,
    pub sets: BTreeMap<SetKey, SetFace>,
    pub destinations: Vec<LibraryToolDestination>,
}

impl LibraryFaces {
    pub fn brush_face(&self, id: u32) -> Option<&BrushFace> {
        self.brushes.get(&id).or_else(|| self.deleted_bases.get(&id).and_then(|base| self.brushes.get(base)))
    }
    pub fn fallback_brush(&self, id: u32) -> Option<u32> {
        self.brushes.contains_key(&id).then_some(id).or_else(|| self.deleted_bases.get(&id).copied())
    }
    pub fn build(tools: &ToolMemory, active_brush: u32, l: &Localizer, prev: &Self) -> Self {
        let resolved = ResolvedLibrary::of(tools);
        let active_set = resolved.set_of(active_brush);
        let deleted_bases = tools.deleted.clone();
        let brushes: BTreeMap<_, _> = resolved.brush_set.iter().map(|(&id, &set)| {
            let base = tools.base_id(id);
            let tool = tools.resolved_operation_tool_in(&resolved, id).unwrap_or_else(|_| tools::tool(base));
            let label = tools.label(id, l).unwrap_or_default().to_string();
            (id, BrushFace { label, icon: tools::icon(base), base, tool, set })
        }).collect();
        let sets: BTreeMap<_, _> = resolved.set_tool.keys().map(|&set| {
            let fallback_reason = (resolved.is_set_hidden(set) || resolved.visible_brushes_of(set, false).is_empty())
                .then(|| tools.resolve_set_activation_in(&resolved, set, l).and_then(|(_, _, r)| r))
                .flatten();
            (set, SetFace { label: resolved.set_label(tools, set, l).to_string(), icon: resolved.set_icon(tools, set), fallback_reason })
        }).collect();
        let destinations = build_destinations(tools, &resolved, false, l);
        let revision = if brushes != prev.brushes || sets != prev.sets || deleted_bases != prev.deleted_bases {
            prev.revision.wrapping_add(1)
        } else { prev.revision };
        Self { revision, active_set, resolved, brushes, deleted_bases, sets, destinations }
    }
}
