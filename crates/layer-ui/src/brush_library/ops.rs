use super::history::TouchedOrder;
use super::{library_tool, library_tool_label, BrushHistoryPatch, BrushSetFamily, BrushValuesDelta, LibraryKey, LibraryRename, ResolvedLibrary, SetKey};
use crate::localization::{Localizer, MessageId};
use crate::tools::{Tool, ToolGroup, ToolMemory};
use layer_core::authored::PortableId;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum BrushLibraryAction {
    OpenLibrary,
    OpenBrush { id: u32 },
    OpenEraserBrush { id: u32 },
    BackToLibrary,
    NewBrushFromCurrent,
    SelectSet { set: SetKey },
    SelectDrawerPickerSet { key: crate::DrawerPickerSetKey },
    SelectRecent,
    SetSearch { query: String },
    BeginRenameSet { set: SetKey },
    BeginRenameLibrary { library: LibraryKey },
    CancelRename,
    OpenSetList { purpose: crate::SetListPurpose },
    SearchSetList { query: String },
    CloseSetList,
    NewSet { tool: Tool },
    NewSetWith { ids: Arc<[u32]> },
    RenameSet { set: SetKey, name: String },
    DuplicateSet { set: SetKey },
    DeleteSet { set: SetKey, brushes: Arc<[u32]> },
    ShowSetUnder { set: SetKey, tool: Option<Tool> },
    SetSetIcon { set: SetKey, icon: Option<ToolGroup> },
    NewLibrary { sets: Vec<SetKey> },
    RenameLibrary { library: LibraryKey, name: String },
    DeleteLibrary { library: LibraryKey, sets: Vec<SetKey>, brushes: Arc<[u32]> },
    MergeLibrary { library: LibraryKey },
    MoveSets { sets: Vec<SetKey>, library: LibraryKey, before: Option<SetKey> },
    ReorderLibrary { library: LibraryKey, to_index: usize },
    FoldLibrary { library: LibraryKey, folded: bool },
    ShowLibrary { library: Option<LibraryKey> },
    OpenForDrop { library: LibraryKey },
    EndDrop,
    Choose { row: crate::GroupRow, extend: bool },
    LetGo,
    RowClicked { row: crate::GroupRow },
    Each { ops: Vec<BrushLibraryOp> },
    StepSet { set: SetKey, delta: i32 },
    MoveBrushes { ids: Arc<[u32]>, destination: SetKey, index: Option<usize> },
    CopyBrushes { ids: Arc<[u32]>, destination: SetKey, index: Option<usize> },
    ReorderBrush { id: u32, set: SetKey, to_index: usize },
    StepBrushes { ids: Vec<u32>, set: SetKey, delta: i32 },
    PinBrush { id: u32 },
    UnpinBrush { id: u32 },
    ShowInLibrary { id: u32 },
    ShowSet { set: SetKey },
    CloseSheet { id: u32 },
    RequestImport,
    RequestExport { target: crate::brush_pack::BrushExportTarget },
    PromptExportAbr { target: crate::brush_pack::BrushExportTarget },
    ConfirmExportAbr { id: u32, target: crate::brush_pack::BrushExportTarget },
    CommitImportPack {
        files: Vec<crate::brush_pack::ImportPackFilePlan>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped: Vec<crate::brush_pack::ImportPackSkipped>,
    },
    SetRestoreBackupMode { id: u32, mode: crate::brush_pack::RestoreBackupMode },
    ConfirmRestoreBackupSheet { id: u32 },
    CommitRestoreBackup {
        pack: Box<crate::brush_pack::BrushPack>,
        mode: crate::brush_pack::RestoreBackupMode,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped: Vec<crate::brush_pack::ImportPackSkipped>,
    },
}

impl BrushLibraryAction {
    pub fn send_brushes(ids: Arc<[u32]>, destination: SetKey, index: Option<usize>, copy: bool) -> Self {
        if copy { Self::CopyBrushes { ids, destination, index } } else { Self::MoveBrushes { ids, destination, index } }
    }

    pub(crate) fn into_op(self, library: LibraryKey) -> Result<BrushLibraryOp, Self> {
        Ok(match self {
            Self::RenameSet { set, name } => BrushLibraryOp::RenameSet { set, name },
            Self::DuplicateSet { set } => BrushLibraryOp::DuplicateSet { set },
            Self::DeleteSet { set, brushes } => BrushLibraryOp::DeleteSet { set, brushes: brushes.to_vec() },
            Self::ShowSetUnder { set, tool } => BrushLibraryOp::ShowSetUnder { set, tool },
            Self::SetSetIcon { set, icon } => BrushLibraryOp::SetSetIcon { set, icon },
            Self::NewLibrary { sets } => BrushLibraryOp::NewLibrary { sets },
            Self::RenameLibrary { library, name } => BrushLibraryOp::RenameLibrary { library, name },
            Self::DeleteLibrary { library, sets, brushes } => BrushLibraryOp::DeleteLibrary { library, sets, brushes: brushes.to_vec() },
            Self::MergeLibrary { library } => BrushLibraryOp::MergeLibrary { library },
            Self::Each { ops } => BrushLibraryOp::Each { ops },
            Self::MoveSets { sets, library, before } => BrushLibraryOp::MoveSets { sets, library, before },
            Self::ReorderLibrary { library, to_index } => BrushLibraryOp::ReorderLibrary { library, to_index },
            Self::StepSet { set, delta } => BrushLibraryOp::StepSet { set, delta, family: None, tool: None },
            Self::MoveBrushes { ids, destination, index } => BrushLibraryOp::MoveBrushes { ids: ids.to_vec(), destination, index, family: None },
            Self::CopyBrushes { ids, destination, index } => BrushLibraryOp::CopyBrushes { ids: ids.to_vec(), destination, index },
            Self::ReorderBrush { id, set, to_index } => BrushLibraryOp::ReorderBrush { id, set, to_index, family: None },
            Self::StepBrushes { ids, set, delta } => BrushLibraryOp::StepBrushes { ids, set, delta, family: None },
            Self::PinBrush { id } => BrushLibraryOp::SetPin { id, pinned: true },
            Self::UnpinBrush { id } => BrushLibraryOp::SetPin { id, pinned: false },
            Self::CommitImportPack { files, skipped } => BrushLibraryOp::ImportPack { files, skipped, library },
            Self::CommitRestoreBackup { pack, mode, skipped } => BrushLibraryOp::RestoreBackup { pack, mode, skipped },
            other => return Err(other),
        })
    }
}

fn format_name_msg(l: &Localizer, id: MessageId, name: &str) -> String {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("name", name);
    l.format(id, &args)
}

fn format_place_msg(l: &Localizer, id: MessageId, name: &str, place: &str, count: usize) -> String {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("name", name);
    args.set("place", place);
    args.set("count", count);
    l.format(id, &args)
}

fn format_deleted_msg(l: &Localizer, name: &str, count: usize) -> String {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("name", name);
    args.set("count", count);
    l.format(MessageId::BRUSH_SETTINGS_DELETED, &args)
}

pub(crate) fn count_name(l: &Localizer, many: MessageId, count: usize) -> Arc<str> { counted(l, many, count, "text") }

pub(crate) fn counted(l: &Localizer, many: MessageId, count: usize, case: &'static str) -> Arc<str> {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("count", count);
    args.set("case", case);
    l.format(many, &args).into()
}

fn brushes_name(tools: &ToolMemory, ids: &[u32], l: &Localizer) -> Arc<str> {
    if let [id] = *ids { tools.label(id, l).unwrap_or_default() } else { count_name(l, MessageId::BRUSH_LIBRARY_COUNT_BRUSHES, ids.len()) }
}

pub(crate) type SlotDelta = (crate::ToolSlotId, Option<crate::ToolVariant>, Option<crate::ToolVariant>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", content = "value", rename_all = "snake_case")]
pub enum BrushLibraryOp {
    NewSet {
        tool: Tool,
        #[serde(default, skip_serializing_if = "LibraryKey::is_main")]
        library: LibraryKey,
        #[serde(default)]
        keep_tool: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        brushes: Vec<u32>,
    },
    RenameSet { set: SetKey, name: String },
    DuplicateSet { set: SetKey },
    DeleteSet { set: SetKey, #[serde(default)] brushes: Vec<u32> },
    ShowSetUnder { set: SetKey, tool: Option<Tool> },
    SetSetIcon { set: SetKey, icon: Option<ToolGroup> },
    NewLibrary { sets: Vec<SetKey> },
    RenameLibrary { library: LibraryKey, name: String },
    DeleteLibrary { library: LibraryKey, sets: Vec<SetKey>, brushes: Vec<u32> },
    MergeLibrary { library: LibraryKey },
    MoveSets { sets: Vec<SetKey>, library: LibraryKey, before: Option<SetKey> },
    Each { ops: Vec<BrushLibraryOp> },
    ReorderLibrary { library: LibraryKey, to_index: usize },
    StepSet {
        set: SetKey,
        delta: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        family: Option<BrushSetFamily>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool: Option<Tool>,
    },
    MoveBrushes {
        ids: Vec<u32>,
        destination: SetKey,
        index: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        family: Option<BrushSetFamily>,
    },
    CopyBrushes { ids: Vec<u32>, destination: SetKey, index: Option<usize> },
    ReorderBrush {
        id: u32,
        set: SetKey,
        to_index: usize,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        family: Option<BrushSetFamily>,
    },
    StepBrushes {
        ids: Vec<u32>,
        set: SetKey,
        delta: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        family: Option<BrushSetFamily>,
    },
    SetPin { id: u32, pinned: bool },
    DuplicateBrush { id: u32, save_as_new: bool },
    RenameBrush { id: u32, name: String },
    UpdateDefault { id: u32 },
    DeleteBrush { id: u32 },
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
    ImportPack {
        files: Vec<crate::brush_pack::ImportPackFilePlan>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped: Vec<crate::brush_pack::ImportPackSkipped>,
        #[serde(default, skip_serializing_if = "LibraryKey::is_main")]
        library: LibraryKey,
    },
    RestoreBackup {
        #[serde(alias = "manifest", deserialize_with = "crate::brush_pack::waiting_pack")]
        pack: Box<crate::brush_pack::BrushPack>,
        mode: crate::brush_pack::RestoreBackupMode,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        skipped: Vec<crate::brush_pack::ImportPackSkipped>,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum BrushOpEffect {
    #[default]
    None,
    CreatedSet(Tool, SetKey),
    Renamed(LibraryRename),
    CreatedLibrary(LibraryKey),
    DuplicatedBrush(u32),
    RenamedBrush(u32),
    UpdatedDefault(u32),
    Moved(String),
    Deleted { brushes: Vec<(u32, u32)>, source_tool: Option<Tool>, notice: String },
    History { redo: bool, step_id: u64, applied_values: Option<u32> },
    EnsuredUids { brushes: Vec<(u32, PortableId)>, sets: Vec<(u32, PortableId)> },
    Imported { notice: String },
    RestoredBackup { notice: String },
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

pub(super) fn apply_patch_with_slots(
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

fn only_what_was_seen(resolved: &ResolvedLibrary, sets: &[SetKey], (seen, brushes): (&[SetKey], &[u32]), l: &Localizer) -> Result<(), String> {
    let new = sets.iter().any(|&set| !seen.contains(&set) || resolved.brushes_of(set).iter().any(|id| !brushes.contains(id)));
    if new { Err(l.text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string()) } else { Ok(()) }
}

fn shown_under(tools: &ToolMemory, set: Option<SetKey>, name: &str, count: usize, l: &Localizer) -> BrushOpEffect {
    let tool = set.and_then(|set| ResolvedLibrary::of(tools).primary_tool_of_set(set)).unwrap_or(Tool::Brush);
    BrushOpEffect::Moved(format_place_msg(l, MessageId::BRUSH_LIBRARY_MOVED, name, &library_tool_label(tool, l), count))
}

impl BrushLibraryReceipt {
    pub(crate) fn replay_committed(&self, tools: &mut ToolMemory, tool_slots: &mut crate::ToolSlotMemory) {
        if let BrushOpEffect::EnsuredUids { sets, .. } = &self.effect {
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
        if let Some(id) = editing.eraser_active && !editing.tools.can_erase(id) {
            editing.eraser_active = editing.tools.deleted.get(&id).copied().filter(|&b| editing.tools.can_erase(b));
        }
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
        let (mut r, mut touched, mut deleted) = (BrushLibraryReceipt::default(), TouchedOrder::default(), Vec::new());
        if let Err(error) = self.step((&before, tools, tool_slots), l, &mut r, &mut touched, &mut deleted) {
            *tools = before;
            return Err(error);
        }
        if r.changed && !matches!(r.effect, BrushOpEffect::History { .. }) {
            r.slot_changes = reconcile_slots(tool_slots, tools, &deleted);
            r.patch = BrushHistoryPatch::diff_for_op(&before, tools, &touched);
            r.patch.allow_equal_names(&before, tools, l);
        }
        Ok(r)
    }

    fn step(
        &self, (before, tools, tool_slots): (&ToolMemory, &mut ToolMemory, &mut crate::ToolSlotMemory), l: &Localizer,
        r: &mut BrushLibraryReceipt, touched: &mut TouchedOrder, deleted: &mut Vec<(u32, u32)>,
    ) -> Result<(), String> {
        match self {
            Self::Each { ops } => {
                let mut first = None;
                for op in ops {
                    let mut one = BrushLibraryReceipt::default();
                    op.step((before, &mut *tools, &mut *tool_slots), l, &mut one, touched, deleted)?;
                    if one.changed { first = first.or(Some(one)); }
                }
                let (Some(op), Some(first)) = (ops.first(), first) else { return Ok(()) };
                let (step, many) = match op {
                    Self::DuplicateSet { .. } => (MessageId::BRUSH_LIBRARY_STEP_DUPLICATE, MessageId::BRUSH_LIBRARY_COUNT_SETS),
                    Self::DeleteSet { .. } => (MessageId::BRUSH_LIBRARY_STEP_DELETE, MessageId::BRUSH_LIBRARY_COUNT_SETS),
                    Self::ShowSetUnder { .. } => (MessageId::BRUSH_LIBRARY_STEP_MOVE, MessageId::BRUSH_LIBRARY_COUNT_SETS),
                    Self::DuplicateBrush { .. } => (MessageId::BRUSH_LIBRARY_STEP_DUPLICATE, MessageId::BRUSH_LIBRARY_COUNT_BRUSHES),
                    Self::DeleteBrush { .. } => (MessageId::BRUSH_LIBRARY_STEP_DELETE, MessageId::BRUSH_LIBRARY_COUNT_BRUSHES),
                    Self::SetPin { pinned: true, .. } => (MessageId::BRUSH_LIBRARY_STEP_PIN, MessageId::BRUSH_LIBRARY_COUNT_BRUSHES),
                    Self::SetPin { .. } => (MessageId::BRUSH_LIBRARY_STEP_UNPIN, MessageId::BRUSH_LIBRARY_COUNT_BRUSHES),
                    _ => return Err("This can't be done to several at once".into()),
                };
                let name = count_name(l, many, ops.len());
                *r = BrushLibraryReceipt { label: format_name_msg(l, step, &name), ..first };
                r.effect = match r.effect.clone() {
                    BrushOpEffect::None => BrushOpEffect::None,
                    BrushOpEffect::Deleted { source_tool, .. } => BrushOpEffect::Deleted { brushes: deleted.clone(), source_tool, notice: format_deleted_msg(l, &name, ops.len()) },
                    BrushOpEffect::Moved(_) => shown_under(tools, r.target_set, &name, ops.len(), l),
                    _ => BrushOpEffect::None,
                };
            }
            Self::NewSet { tool, library, keep_tool, brushes } => {
                let live: Vec<u32> = brushes.iter().copied().filter(|&id| tools.exists(id)).collect();
                if !brushes.is_empty() && live.is_empty() { return Ok(()); }
                let tool = library_tool(*tool);
                let key = tools.new_set(tool, *library, l)?;
                if *keep_tool && BrushSetFamily::Drawing.tools().contains(&tool) { tools.show_set_under(key, Some(tool))?; }
                touched.sets.push(key);
                if !live.is_empty() {
                    touched.brushes = tools.move_brushes_scoped(&live, key, None, None, l)?;
                }
                (r.changed, r.label, r.target_set, r.effect) = (true, l.text(MessageId::BRUSH_LIBRARY_NEW_SET).to_string(), Some(key), BrushOpEffect::CreatedSet(tool, key));
            }
            Self::RenameSet { set, name } => {
                tools.rename_set(*set, name, l)?;
                (r.changed, r.label, r.target_set, r.effect) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_RENAME, name.trim()), Some(*set), BrushOpEffect::Renamed(LibraryRename::Set(*set)));
            }
            Self::DuplicateSet { set } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                let key = tools.duplicate_set(*set, l)?;
                let tool = ResolvedLibrary::of(tools).primary_tool_of_set(key).unwrap_or(Tool::Brush);
                touched.sets.push(key);
                touched.brushes.extend(tools.members.get(&key).into_iter().flatten());
                (r.changed, r.label, r.target_set, r.effect) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_DUPLICATE, &name), Some(key), BrushOpEffect::CreatedSet(tool, key));
            }
            Self::DeleteSet { set, brushes } => {
                let resolved_before = ResolvedLibrary::of(tools);
                let name = resolved_before.set_label(tools, *set, l);
                let source_tool = resolved_before.primary_tool_of_set(*set).ok_or("Unknown brush set")?;
                touched.sets.push(*set);
                only_what_was_seen(&resolved_before, &[*set], (&[*set], brushes), l)?;
                touched.brushes.extend(resolved_before.brushes_of(*set));
                deleted.extend(tools.delete_sets(&[*set], l)?.into_iter().map(|id| (id, before.base_id(id))));
                touched.pins = deleted.iter().map(|&(id, _)| id).collect();
                (r.changed, r.label, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_DELETE, &name), Some(*set));
                r.effect = BrushOpEffect::Deleted { brushes: deleted.clone(), source_tool: Some(source_tool), notice: format_deleted_msg(l, &name, 1) };
            }
            Self::ShowSetUnder { set, tool } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                if tools.show_set_under(*set, *tool)? {
                    (r.changed, r.label, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_MOVE, &name), Some(*set));
                    r.effect = shown_under(tools, r.target_set, &name, 1, l);
                }
            }
            Self::SetSetIcon { set, icon } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                if tools.set_set_icon(*set, *icon)? {
                    (r.changed, r.label, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_ICON, &name), Some(*set));
                }
            }
            Self::NewLibrary { sets } => {
                if !sets.is_empty() && !sets.iter().any(|&set| ResolvedLibrary::of(tools).has_set(set)) { return Ok(()); }
                let key = tools.new_library(l);
                touched.libraries.push(key);
                touched.sets = tools.move_sets(sets, key, None, l)?;
                (r.changed, r.label, r.target_set, r.effect) = (true, l.text(MessageId::BRUSH_LIBRARY_NEW_LIBRARY).to_string(), touched.sets.first().copied(), BrushOpEffect::CreatedLibrary(key));
            }
            Self::RenameLibrary { library, name } => {
                tools.rename_library(*library, name, l)?;
                (r.changed, r.label) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_RENAME, name.trim()));
                r.effect = BrushOpEffect::Renamed(LibraryRename::Library(*library));
            }
            Self::DeleteLibrary { library, sets, brushes } => {
                let resolved = ResolvedLibrary::of(tools);
                let name = resolved.library_label(tools, *library, l);
                touched.libraries.push(*library);
                touched.sets = resolved.sets_of_library(*library).to_vec();
                let own: Vec<SetKey> = touched.sets.iter().copied().filter(|set| set.is_own()).collect();
                only_what_was_seen(&resolved, &own, (sets, brushes), l)?;
                touched.brushes = own.iter().flat_map(|&set| resolved.brushes_of(set)).copied().collect();
                deleted.extend(tools.delete_library(*library, l)?.into_iter().map(|id| (id, before.base_id(id))));
                touched.pins = deleted.iter().map(|&(id, _)| id).collect();
                (r.changed, r.label) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_DELETE, &name));
                let notice = if own.is_empty() { format_deleted_msg(l, &name, 1) } else {
                    let mut args = fluent_bundle::FluentArgs::new();
                    args.set("name", name.as_ref());
                    args.set("count", own.len());
                    l.format(MessageId::BRUSH_LIBRARY_LIBRARY_DELETED, &args)
                };
                r.effect = BrushOpEffect::Deleted { brushes: deleted.clone(), source_tool: None, notice };
            }
            Self::MergeLibrary { library } => {
                let resolved = ResolvedLibrary::of(tools);
                let name = resolved.library_label(tools, *library, l);
                touched.libraries.push(*library);
                touched.sets = tools.merge_library(*library, l)?;
                let notice = format_place_msg(l, MessageId::BRUSH_LIBRARY_MERGED, &name, &resolved.library_label(tools, LibraryKey::Main, l), 1);
                (r.changed, r.label) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_MERGE, &name));
                r.effect = BrushOpEffect::Moved(notice);
            }
            Self::MoveSets { sets, library, before: place } => {
                let resolved = ResolvedLibrary::of(tools);
                touched.sets = tools.move_sets(sets, *library, *place, l)?;
                if let Some(&first) = touched.sets.first() {
                    let arriving: Vec<_> = touched.sets.iter().copied().filter(|&set| resolved.library_of(set) != *library).collect();
                    let within = arriving.is_empty();
                    let named = if within { &touched.sets } else { &arriving };
                    let count = named.len();
                    let name = if count == 1 { resolved.set_label(before, named[0], l) } else { count_name(l, MessageId::BRUSH_LIBRARY_COUNT_SETS, count) };
                    let step = if within { MessageId::BRUSH_LIBRARY_STEP_REORDER } else { MessageId::BRUSH_LIBRARY_STEP_MOVE };
                    (r.changed, r.label, r.target_set) = (true, format_name_msg(l, step, &name), Some(first));
                    if !within {
                        let notice = format_place_msg(l, MessageId::BRUSH_LIBRARY_MOVED, &name, &resolved.library_label(tools, *library, l), count);
                        r.effect = BrushOpEffect::Moved(notice);
                    }
                }
            }
            Self::ReorderLibrary { library, to_index } => {
                let name = ResolvedLibrary::of(tools).library_label(tools, *library, l);
                if tools.reorder_library(*library, *to_index)? {
                    touched.libraries.push(*library);
                    (r.changed, r.label) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_REORDER, &name));
                }
            }
            Self::StepSet { set, delta, family, tool } => {
                let name = ResolvedLibrary::of(tools).set_label(tools, *set, l);
                if tools.step_set_scoped(*set, *delta, *family, *tool)? {
                    touched.sets.push(*set);
                    (r.changed, r.label, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_MOVE, &name), Some(*set));
                }
            }
            Self::MoveBrushes { ids, destination, index, family } => {
                let ids = &ResolvedLibrary::of(tools).brushes_to_send(ids, *destination)?;
                let arriving: Vec<_> = ids.iter().copied().filter(|&id| tools.set_of(id) != Some(*destination)).collect();
                let name = brushes_name(tools, if arriving.is_empty() { ids } else { &arriving }, l);
                touched.brushes = tools.move_brushes_scoped(ids, *destination, *index, *family, l)?;
                if !touched.brushes.is_empty() {
                    let place = ResolvedLibrary::of(tools).set_label(tools, *destination, l);
                    let notice = format_place_msg(l, MessageId::BRUSH_LIBRARY_MOVED, &name, &place, arriving.len());
                    (r.changed, r.label, r.target_brush, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_MOVE, &name), ids.first().copied(), Some(*destination));
                    if !arriving.is_empty() { r.effect = BrushOpEffect::Moved(notice); }
                }
            }
            Self::CopyBrushes { ids, destination, index } => {
                let ids = &ResolvedLibrary::of(tools).brushes_to_send(ids, *destination)?;
                let name = brushes_name(tools, ids, l);
                let created = tools.copy_brushes(ids, *destination, *index, l)?;
                if !created.is_empty() {
                    let place = ResolvedLibrary::of(tools).set_label(tools, *destination, l);
                    let notice = format_place_msg(l, MessageId::BRUSH_LIBRARY_COPIED, &name, &place, created.len());
                    let label = format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_COPY, &name);
                    (r.changed, r.label, r.target_brush, r.target_set, r.effect) = (true, label, created.first().copied(), Some(*destination), BrushOpEffect::Moved(notice));
                    touched.brushes = created;
                }
            }
            Self::ReorderBrush { id, set, to_index, family } => {
                let name = tools.label(*id, l).unwrap_or_default();
                touched.brushes = tools.reorder_brush_scoped(*id, *set, *to_index, *family)?;
                if !touched.brushes.is_empty() {
                    (r.changed, r.label, r.target_brush, r.target_set) = (true, format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_REORDER, &name), Some(*id), Some(*set));
                }
            }
            Self::StepBrushes { ids, set, delta, family } => {
                let label = format_name_msg(l, MessageId::BRUSH_LIBRARY_STEP_MOVE, &brushes_name(tools, ids, l));
                touched.brushes = tools.step_brushes_scoped(ids, *set, *delta, *family)?;
                if !touched.brushes.is_empty() {
                    (r.changed, r.label, r.target_brush, r.target_set) = (true, label, ids.first().copied(), Some(*set));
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
                tools.update_default(*id, l)?;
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
                r.effect = BrushOpEffect::Deleted { brushes: deleted.clone(), source_tool: None, notice: format_deleted_msg(l, &name, 1) };
            }
            Self::ApplyHistory { redo, step_id, label, target_brush, target_set, patch, slot_changes } => {
                if !patch.can_apply(tools, *redo, l) {
                    return Err(l.text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string());
                }
                apply_patch_with_slots(patch, slot_changes, tools, tool_slots, *redo);
                (r.changed, r.label, r.target_brush, r.target_set) = (true, label.clone(), *target_brush, *target_set);
                r.effect = BrushOpEffect::History { redo: *redo, step_id: *step_id, applied_values: None };
            }
            Self::ApplyValuesHistory { redo, step_id, preset, delta } => {
                if !delta.can_apply(tools, *preset, *redo) {
                    return Err(l.text(MessageId::BRUSH_LIBRARY_CHANGED_IN_OTHER_WINDOW).to_string());
                }
                delta.apply(tools, *preset, *redo);
                (r.changed, r.target_brush) = (true, Some(*preset));
                r.effect = BrushOpEffect::History { redo: *redo, step_id: *step_id, applied_values: Some(*preset) };
            }
            Self::EnsureUids { sets, .. } => {
                r.effect = BrushOpEffect::EnsuredUids {
                    brushes: Vec::new(),
                    sets: sets.iter().filter_map(|&id| tools.ensure_set_uid(id).map(|u| (id, u))).collect(),
                };
            }
            Self::ImportPack { files, skipped, library } => {
                let imported = crate::brush_pack::apply_import_pack(tools, files, *library, l)?;
                let (count, resolved_after) = (imported.created_brushes.len(), ResolvedLibrary::of(tools));
                let mut places: Vec<_> = imported.created_libraries.iter().map(|&library| resolved_after.library_label(tools, library, l)).collect();
                places.extend(imported.created_sets.iter()
                    .filter(|&&set| !imported.created_libraries.contains(&resolved_after.library_of(set)))
                    .map(|&set| resolved_after.set_label(tools, set, l)));
                let mut args = fluent_bundle::FluentArgs::new();
                args.set("count", count as i64);
                let label = l.format(MessageId::BRUSH_LIBRARY_STEP_IMPORT, &args);
                args.set("sets", match &places[..] {
                    [place] => place.to_string(),
                    _ => count_name(l, MessageId::BRUSH_LIBRARY_COUNT_SETS, imported.created_sets.iter().filter(|&&set| !resolved_after.brushes_of(set).is_empty()).count()).to_string(),
                });
                let mut notice_parts = vec![l.format(MessageId::BRUSH_LIBRARY_NOTICE_IMPORTED, &args)];
                notice_parts.extend(skipped.iter().map(ToString::to_string));
                for file in files {
                    let mut seen_notes = Vec::new();
                    for note in &file.notes {
                        let msg = note.message(l);
                        if !seen_notes.contains(&msg) { seen_notes.push(msg); }
                    }
                    if !seen_notes.is_empty() {
                        notice_parts.push(format!("{}: {}", file.source_name, seen_notes.join(" ")));
                    }
                }
                let notice = notice_parts.join("\n");
                let (first_brush, first_set) = (imported.created_brushes.first().copied(), imported.created_sets.first().copied());
                (touched.libraries, touched.sets, touched.brushes) = (imported.created_libraries, imported.created_sets, imported.created_brushes);
                (r.changed, r.label, r.target_brush, r.target_set) = (true, label, first_brush, first_set);
                r.effect = BrushOpEffect::Imported { notice };
            }
            Self::RestoreBackup { pack, mode, skipped } => {
                let restored = crate::brush_pack::apply_restore_backup(tools, pack, *mode, l)?;
                r.changed = restored.changed;
                if restored.changed {
                    (touched.restored, touched.pins, r.label) = (true, restored.touched_pins, l.text(MessageId::BRUSH_LIBRARY_STEP_RESTORE).to_string());
                    touched.libraries = before.ordered_libraries().into_iter().chain(tools.ordered_libraries()).collect();
                }
                let restored = l.text(MessageId::BRUSH_LIBRARY_NOTICE_RESTORED).to_string();
                r.effect = BrushOpEffect::RestoredBackup { notice: std::iter::once(restored).chain(skipped.iter().map(ToString::to_string)).collect::<Vec<_>>().join("\n") };
            }
        }
        Ok(())
    }
}
