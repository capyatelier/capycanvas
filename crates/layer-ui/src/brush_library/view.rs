use super::{count_name, BrushLibraryAction, BrushSetFamily, BrushSwipeAction, LibraryKey, LibrarySource, SetKey};
use crate::localization::{Localizer, MessageId};
use crate::row_group::{GroupRow, LibraryGroup, RowGroup, ShownList};
use crate::tools::Tool;
use crate::{LayerDropPosition, SetListKey, UiAction};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum BrushLibrarySheet {
    RestoreBackup {
        id: u32,
        token: u64,
        source_name: String,
        asset_count: usize,
        asset_bytes: u64,
        capacity: crate::paper_library::BrushAssetCapacity,
        mixed_other_files: bool,
        mode: crate::brush_pack::RestoreBackupMode,
    },
    ExportAbr {
        id: u32,
        target: crate::brush_pack::BrushExportTarget,
        name: String,
        notes: Vec<String>,
    },
}

impl BrushLibrarySheet {
    pub(crate) fn id(&self) -> u32 {
        match self {
            Self::RestoreBackup { id, .. } | Self::ExportAbr { id, .. } => *id,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AboutBrushField { pub label: Arc<str>, pub value: String }

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrushLibrarySheetView {
    RestoreBackup {
        id: u32,
        title: Arc<str>, body: Arc<str>, source_name: String, mode: crate::brush_pack::RestoreBackupMode,
        merge_label: Arc<str>, merge_detail: Arc<str>, replace_label: Arc<str>, replace_detail: Arc<str>,
        mixed_note: Option<Arc<str>>, capacity_error: Option<String>, can_confirm: bool, confirm_label: Arc<str>,
    },
    ExportAbr { id: u32, target: crate::brush_pack::BrushExportTarget, title: Arc<str>, body: String, notes: Vec<String>, confirm_label: Arc<str> },
}

impl BrushLibrarySheetView {
    pub fn id(&self) -> u32 {
        match self {
            Self::RestoreBackup { id, .. } | Self::ExportAbr { id, .. } => *id,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowMark { #[default] Plain, Open, Accent }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct RowSteps { pub up: bool, pub down: bool }

impl RowSteps {
    pub(crate) fn at(index: usize, total: usize) -> Self { Self { up: index > 0, down: index + 1 < total } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryRename { Set(SetKey), Library(LibraryKey) }

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LibrarySideRow { Recent, Heading(usize), Set(usize) }

#[derive(Clone, Debug, PartialEq)]
pub struct SideDrop { pub row: usize, pub position: LayerDropPosition, pub action: Option<BrushLibraryAction> }

fn beside(after: bool) -> LayerDropPosition { if after { LayerDropPosition::Below } else { LayerDropPosition::Above } }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LibraryHeading {
    pub key: LibraryKey, pub label: Arc<str>, pub folded: bool, pub sprung: bool, pub mark: RowMark, pub steps: RowSteps,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LibrarySetRow {
    pub key: SetKey, pub library: LibraryKey, pub tool: Tool, pub label: Arc<str>, pub icon: &'static str, pub count: usize,
    pub own: bool, pub selected: bool, pub chosen: bool, pub mark: RowMark, pub movable: bool, pub steps: RowSteps,
    pub accessible_name: String, pub swipe_actions: Vec<BrushSwipeAction>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RowPlace { pub full: Arc<str>, pub shown: [Arc<str>; 2] }

impl RowPlace {
    pub fn shown(&self) -> [&str; 2] { self.shown.each_ref().map(|text| &**text) }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LibraryBrushRow {
    pub id: u32, pub set: Option<SetKey>, pub tool: Tool, pub label: Arc<str>, pub place: Option<RowPlace>,
    pub icon: &'static str, pub own: bool, pub changed: bool, pub pinned: bool,
    pub active: bool, pub chosen: bool, pub steps: RowSteps, pub source_file: Option<String>,
    pub accessible_name: String, pub swipe_actions: Vec<BrushSwipeAction>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct LibraryReveal { pub epoch: u64, pub rows: BTreeSet<SetListKey> }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BrushLibraryView {
    pub eyebrow: Arc<str>, pub tool: Tool, pub tool_label: Arc<str>, pub tool_icon: &'static str,
    pub family: Option<BrushSetFamily>, pub anchored: bool,
    pub source: LibrarySource, pub choosing: bool, pub recent_mark: RowMark, pub rows: Vec<LibrarySideRow>,
    pub headings: Vec<LibraryHeading>, pub sets: Vec<LibrarySetRow>,
    pub set_title: Arc<str>, pub set_count: usize, pub renaming: Option<LibraryRename>,
    pub name_check: Option<crate::BrushNameCheck>, pub brushes: Vec<LibraryBrushRow>, pub reveal: LibraryReveal,
    pub search_query: String,
    pub share_preferred: bool,
    pub destinations: Arc<crate::LibraryDestinations>,
    pub sheet: Option<BrushLibrarySheetView>,
}

pub(crate) fn lib_action(action: BrushLibraryAction) -> UiAction {
    UiAction::BrushLibrary { action }
}

impl BrushLibraryView {
    pub fn active_set(&self) -> Option<SetKey> {
        match self.source {
            LibrarySource::Set { set } => Some(set),
            LibrarySource::Recent | LibrarySource::Search { .. } => None,
        }
    }

    pub(crate) fn shown_list(&self) -> ShownList { (self.source.clone(), self.destinations.shown) }

    pub(crate) fn choose(&self, group: Option<LibraryGroup>, clicked: Option<GroupRow>, row: GroupRow, extend: bool) -> Option<LibraryGroup> {
        let (sets, brushes) = match group.clone() {
            Some(LibraryGroup::Sets(group)) => (Some(group), None),
            Some(LibraryGroup::Brushes(group)) => (None, Some(group)),
            None => (None, None),
        };
        match row {
            GroupRow::Set(set) => {
                let shown: Vec<_> = self.sets.iter().filter(|row| row.movable).map(|row| row.key).collect();
                let clicked = self.active_set().filter(|&set| clicked == Some(GroupRow::Set(set)) && shown.contains(&set));
                if shown.contains(&set) { RowGroup::choose(sets, &shown, clicked, set, extend).map(LibraryGroup::Sets) } else { group }
            }
            GroupRow::Brush(id) => {
                let shown: Vec<_> = self.brushes.iter().map(|row| row.id).collect();
                let clicked = self.brushes.iter().map(|row| row.id).find(|&id| clicked == Some(GroupRow::Brush(id)));
                if shown.contains(&id) { RowGroup::choose(brushes, &shown, clicked, id, extend).map(LibraryGroup::Brushes) } else { group }
            }
        }
    }

    pub(crate) fn still_chosen(&self, group: LibraryGroup) -> Option<LibraryGroup> {
        match group {
            LibraryGroup::Sets(group) => group.keep(self.sets.iter().map(|row| row.key)).map(LibraryGroup::Sets),
            LibraryGroup::Brushes(group) => group.keep(self.brushes.iter().map(|row| row.id)).map(LibraryGroup::Brushes),
        }
    }

    pub fn group_click(&self, row: GroupRow, toggles: bool, extend: bool) -> Option<UiAction> {
        let in_use = || match row {
            GroupRow::Set(set) => self.active_set() == Some(set),
            GroupRow::Brush(id) => self.brushes.iter().any(|row| row.id == id && row.active),
        };
        if toggles || extend { return Some(lib_action(BrushLibraryAction::Choose { row, extend })); }
        (self.choosing && in_use()).then(|| lib_action(BrushLibraryAction::LetGo))
    }

    pub fn sets_with(&self, set: SetKey) -> Vec<SetKey> {
        let chosen: Vec<_> = self.sets.iter().filter(|row| row.chosen).map(|row| row.key).collect();
        if chosen.contains(&set) { chosen } else { vec![set] }
    }

    pub fn brushes_with(&self, id: u32) -> Arc<[u32]> {
        let chosen: Arc<[u32]> = self.brushes.iter().filter(|row| row.chosen).map(|row| row.id).collect();
        if chosen.contains(&id) { chosen } else { [id].into() }
    }

    pub fn together(&self, row: GroupRow, loc: &Localizer) -> Option<Arc<str>> {
        let (count, many) = match row {
            GroupRow::Set(set) => (self.sets_with(set).len(), MessageId::BRUSH_LIBRARY_COUNT_SETS),
            GroupRow::Brush(id) => (self.brushes_with(id).len(), MessageId::BRUSH_LIBRARY_COUNT_BRUSHES),
        };
        (count > 1).then(|| count_name(loc, many, count))
    }

    pub fn drop_sets(&self, sets: Vec<SetKey>, row: usize, after: bool) -> Option<SideDrop> {
        match *self.rows.get(row)? {
            LibrarySideRow::Set(over) => {
                let over = self.sets.get(over).filter(|over| over.movable)?.key;
                let shown: Vec<SetKey> = self.sets.iter().map(|row| row.key).collect();
                Some(SideDrop { row, position: beside(after), action: self.destinations.place_sets(&shown, sets, over, after) })
            }
            LibrarySideRow::Heading(index) => {
                let library = self.headings[index].key;
                let moves = sets.iter().any(|&set| self.destinations.set(set).is_some_and(|row| row.library != library));
                moves.then_some(SideDrop {
                    row, position: LayerDropPosition::Into,
                    action: Some(BrushLibraryAction::MoveSets { sets, library, before: None }),
                })
            }
            LibrarySideRow::Recent => None,
        }
    }

    pub fn drop_library(&self, library: LibraryKey, row: usize, after: bool) -> Option<SideDrop> {
        let starts: Vec<usize> = self.rows.iter().enumerate().filter(|(_, row)| matches!(row, LibrarySideRow::Heading(_))).map(|(index, _)| index).collect();
        let over = starts.partition_point(|&start| start <= row).checked_sub(1)?;
        let (start, end) = (starts[over], starts.get(over + 1).copied().unwrap_or(self.rows.len()));
        let below = (row - start) * 2 + usize::from(after) >= end - start;
        let from = self.headings.iter().position(|heading| heading.key == library)?;
        let gap = over + usize::from(below);
        let to_index = gap - usize::from(gap > from);
        Some(SideDrop {
            row: if below { end - 1 } else { start }, position: beside(below),
            action: (to_index != from).then_some(BrushLibraryAction::ReorderLibrary { library, to_index }),
        })
    }

    pub fn drop_brushes(&self, ids: Arc<[u32]>, from: Option<SetKey>, over: Option<(usize, bool)>, copy: bool) -> Option<Option<BrushLibraryAction>> {
        let set = self.active_set()?;
        let gap = over.map(|(index, after)| index + usize::from(after));
        let (&[id], true) = (&ids[..], from == Some(set)) else { return (from != Some(set) || gap.is_some() && !copy).then(|| Some(BrushLibraryAction::send_brushes(ids, set, gap, copy))) };
        let gap = gap.filter(|_| !copy)?;
        let at = self.brushes.iter().position(|row| row.id == id)?;
        let to_index = gap - usize::from(gap > at);
        Some((to_index != at).then_some(BrushLibraryAction::ReorderBrush { id, set, to_index }))
    }

    pub fn end_drop(&self) -> Option<UiAction> {
        self.headings.iter().any(|heading| heading.sprung).then(|| lib_action(BrushLibraryAction::EndDrop))
    }

    pub fn step_library(&self, library: LibraryKey, delta: i32) -> Option<UiAction> {
        let at = self.headings.iter().position(|heading| heading.key == library)?;
        let allowed = if delta < 0 { self.headings[at].steps.up } else { self.headings[at].steps.down };
        allowed.then(|| lib_action(BrushLibraryAction::ReorderLibrary { library, to_index: at.saturating_add_signed(delta as isize) }))
    }

    pub fn row_looked_at(&self) -> Option<usize> {
        match self.source {
            LibrarySource::Recent => self.rows.iter().position(|row| *row == LibrarySideRow::Recent),
            LibrarySource::Set { set } => self.row_of(SetListKey::Set(set)),
            LibrarySource::Search { .. } => None,
        }
    }

    fn row_of(&self, key: SetListKey) -> Option<usize> {
        let library = match key { SetListKey::Set(set) => self.destinations.set(set).map(|set| set.library), _ => None };
        self.rows.iter().position(|row| match *row {
            LibrarySideRow::Recent => false,
            LibrarySideRow::Heading(index) => {
                let heading = &self.headings[index];
                SetListKey::Library(heading.key) == key || heading.folded && Some(heading.key) == library
            }
            LibrarySideRow::Set(index) => SetListKey::Set(self.sets[index].key) == key,
        })
    }

    pub fn revealed_rows(&self) -> Option<[usize; 2]> { self.revealed(|key| self.row_of(key)) }

    pub fn revealed_brushes(&self) -> Option<[usize; 2]> {
        self.revealed(|key| self.brushes.iter().position(|row| SetListKey::Brush(row.id) == key))
    }

    fn revealed(&self, place: impl Fn(SetListKey) -> Option<usize>) -> Option<[usize; 2]> {
        let places: Vec<_> = self.reveal.rows.iter().filter_map(|&key| place(key)).collect();
        Some([*places.iter().min()?, *places.iter().max()?])
    }

    pub fn names_title(&self) -> bool { self.renaming_library().is_some() && self.destinations.shown.is_some() }

    pub fn renaming_set(&self) -> Option<SetKey> {
        match self.renaming { Some(LibraryRename::Set(set)) => Some(set), _ => None }
    }

    pub fn renaming_library(&self) -> Option<LibraryKey> {
        match self.renaming { Some(LibraryRename::Library(library)) => Some(library), _ => None }
    }

    pub fn renaming_name(&self) -> &str {
        match self.renaming {
            Some(LibraryRename::Set(set)) => self.destinations.set(set).map_or("", |row| &row.label),
            Some(LibraryRename::Library(library)) => self.destinations.library(library).map_or("", |row| &row.label),
            None => "",
        }
    }

    pub fn rename_action(&self, name: &str) -> Option<UiAction> {
        if self.name_check.as_ref()?.error(name).is_some() { return None; }
        let name = name.trim().to_string();
        Some(lib_action(match self.renaming? {
            _ if name == self.renaming_name() => BrushLibraryAction::CancelRename,
            LibraryRename::Set(set) => BrushLibraryAction::RenameSet { set, name },
            LibraryRename::Library(library) => BrushLibraryAction::RenameLibrary { library, name },
        }))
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
        let new_library = crate::ContextMenuItem::command(
            loc.text(MessageId::BRUSH_LIBRARY_NEW_LIBRARY).to_string(),
            lib_action(BrushLibraryAction::NewLibrary { sets: Vec::new() }),
        );
        let import = crate::ContextMenuItem::command(
            loc.text(MessageId::BRUSH_LIBRARY_IMPORT).to_string(),
            lib_action(BrushLibraryAction::RequestImport),
        );
        let backup = crate::ContextMenuItem::command(
            loc.text(MessageId::BRUSH_LIBRARY_EXPORT_BACKUP).to_string(),
            lib_action(BrushLibraryAction::RequestExport { target: crate::brush_pack::BrushExportTarget::LibraryBackup }),
        );
        crate::ContextMenu { title: self.eyebrow.to_string(), sections: vec![vec![new_brush, new_set, new_library], vec![import, backup]] }
    }

    pub fn set_menu(&self, set: SetKey, loc: &Localizer) -> Option<crate::ContextMenu> {
        match self.sets_with(set)[..] {
            [_] => self.destinations.set_menu(set, self.share_preferred, loc),
            ref sets => Some(self.destinations.sets_menu(sets, loc)),
        }
    }

    pub fn library_menu(&self, library: LibraryKey, loc: &Localizer) -> Option<crate::ContextMenu> {
        self.destinations.library_menu(library, self.share_preferred, loc)
    }

    pub fn brush_menu(&self, id: u32, loc: &Localizer) -> Option<crate::ContextMenu> {
        let row = self.brushes.iter().find(|r| r.id == id)?;
        if self.brushes_with(id).len() > 1 {
            return Some(self.destinations.brushes_menu(&self.brushes.iter().filter(|row| row.chosen).collect::<Vec<_>>(), loc));
        }
        let edit = if self.family == Some(BrushSetFamily::Eraser) { BrushLibraryAction::OpenEraserBrush { id } } else { BrushLibraryAction::OpenBrush { id } };
        let mut menu = self.destinations.brush_menu(
            crate::BrushMenuRow { id, label: &row.label, changed: row.changed, placed: row.set.is_some(), edit: lib_action(edit) }, self.share_preferred, loc,
        );
        if self.active_set().is_none() && row.set.is_some() {
            menu.sections[0].push(crate::ContextMenuItem::command(
                loc.text(MessageId::BRUSH_LIBRARY_SHOW_IN_SET).to_string(), lib_action(BrushLibraryAction::ShowInLibrary { id }),
            ));
        }
        Some(menu)
    }
}
