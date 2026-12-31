use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::brush_library::{count_name, counted, lib_action, library_tool_label, BrushLibraryOp, LibraryBrushRow, ResolvedLibrary, RowMark, RowPlace};
use crate::brush_pack::BrushExportTarget;
use crate::tools::ToolMemory;
use crate::{BrushLibraryAction, BrushMenuAction, BrushSetFamily, BrushSettingsAction, CommandId, ContextMenu, ContextMenuItem, LibraryKey, Localizer, MessageId, SetKey, Tool, ToolGroup, ToolSetItem, UiAction};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LibraryDestination { pub key: LibraryKey, pub label: Arc<str>, pub sets: usize }

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LibrarySetDestination {
    pub key: SetKey,
    pub library: LibraryKey,
    pub label: Arc<str>,
    pub icon: &'static str,
    pub chosen_icon: Option<ToolGroup>,
    pub automatic_icon: &'static str,
    pub own: bool,
    pub brushes: Arc<[u32]>,
    pub show_under: Option<Tool>,
    pub can_show_under: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct LibraryDestinations {
    pub libraries: Vec<LibraryDestination>,
    pub sets: Vec<LibrarySetDestination>,
    pub shown: Option<LibraryKey>,
    pub pinned: Vec<u32>,
}

pub struct BrushMenuRow<'a> { pub id: u32, pub label: &'a str, pub changed: bool, pub placed: bool, pub edit: UiAction }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SetListPurpose { MoveBrushes { ids: Arc<[u32]> }, ToolSet }

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SetListSession { pub purpose: SetListPurpose, pub query: String, pub from_drawer: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetListKey { Library(LibraryKey), Set(SetKey), Brush(u32), NewSet }

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SetListRow {
    pub key: SetListKey, pub label: Arc<str>, pub place: Option<RowPlace>, pub icon: Option<&'static str>, pub mark: RowMark,
    pub enabled: bool, pub action: Option<UiAction>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SetListView {
    pub title: Arc<str>, pub placeholder: Arc<str>, pub query: String, pub rows: Vec<SetListRow>, pub empty: Option<Arc<str>>,
}

impl SetListView {
    pub(crate) fn new([title, placeholder, empty]: [MessageId; 3], query: &str, rows: Vec<SetListRow>, loc: &Localizer) -> Self {
        Self { title: loc.text(title), placeholder: loc.text(placeholder), query: query.to_owned(), empty: rows.is_empty().then(|| loc.text(empty)), rows }
    }
    fn enabled(&self) -> impl Iterator<Item = &SetListRow> { self.rows.iter().filter(|row| row.enabled && row.action.is_some()) }
    pub fn choices(&self) -> Vec<SetListKey> { self.enabled().map(|row| row.key).collect() }
    pub fn start(&self) -> Option<SetListKey> {
        let query = crate::search::normalize(&self.query);
        let words: Vec<_> = query.split_whitespace().collect();
        let named = |row: &&SetListRow| crate::search::found(&words, [&*row.label]);
        let matchable = || self.enabled().filter(|row| row.key != SetListKey::NewSet);
        let row = if words.is_empty() {
            self.enabled().find(|row| row.mark == RowMark::Accent)
        } else {
            matchable().find(named)
                .or_else(|| matchable().find(|row| !matches!(row.key, SetListKey::Library(_))))
                .or_else(|| (self.rows.len() == 1).then(|| self.enabled().next()).flatten())
        };
        row.map(|row| row.key)
    }
}

fn command(loc: &Localizer, message: MessageId, action: BrushLibraryAction) -> ContextMenuItem {
    ContextMenuItem::command(loc.text(message).to_string(), lib_action(action))
}

fn each(ops: impl Iterator<Item = BrushLibraryOp>) -> UiAction { lib_action(BrushLibraryAction::Each { ops: ops.collect() }) }

fn icon_menu(row: &LibrarySetDestination, loc: &Localizer) -> ContextMenuItem {
    let choice = |icon: Option<ToolGroup>, label: Arc<str>, picture| {
        let action = lib_action(BrushLibraryAction::SetSetIcon { set: row.key, icon });
        ContextMenuItem::command(label.to_string(), action).radio(row.chosen_icon == icon).as_filled_icon_choice(picture)
    };
    let automatic = choice(None, loc.text(MessageId::SETTINGS_CURSOR_AUTOMATIC), row.automatic_icon);
    let icons = ToolGroup::ALL.into_iter().map(|group| choice(Some(group), group.localized_label(loc), group.icon())).collect();
    ContextMenuItem::submenu(&loc.text(MessageId::BRUSH_LIBRARY_ICON), vec![vec![automatic], icons])
}

fn place_message(loc: &Localizer, message: MessageId, name: &str) -> String {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("name", name);
    loc.format(message, &args)
}

pub(crate) fn export_menu(target: BrushExportTarget, share_preferred: bool, loc: &Localizer) -> ContextMenuItem {
    let abr = command(loc, MessageId::BRUSH_LIBRARY_EXPORT_PHOTOSHOP_ABR, BrushLibraryAction::PromptExportAbr { target: target.clone() });
    let label = if share_preferred { MessageId::BRUSH_LIBRARY_SHARE_ACTION } else { MessageId::BRUSH_LIBRARY_EXPORT_ACTION };
    ContextMenuItem::submenu(&loc.text(label), vec![vec![
        command(loc, MessageId::BRUSH_LIBRARY_EXPORT_CAPY, BrushLibraryAction::RequestExport { target }), abr,
    ]])
}

impl LibraryDestinations {
    pub(crate) fn of(tools: &ToolMemory, resolved: &ResolvedLibrary, l: &Localizer) -> Self {
        let sets_of = |library| resolved.sets_of_library(library).iter().copied();
        let own = |key| if let SetKey::Own(id) = key { tools.sets.get(&id) } else { None };
        Self {
            libraries: resolved.libraries.iter().map(|&key| LibraryDestination {
                key, label: resolved.library_label(tools, key, l),
                sets: sets_of(key).count(),
            }).collect(),
            sets: resolved.libraries.iter().flat_map(|&library| sets_of(library).map(move |key| (library, key))).map(|(library, key)| LibrarySetDestination {
                key, library,
                label: resolved.set_label(tools, key, l),
                icon: resolved.set_icon(tools, key),
                chosen_icon: own(key).and_then(|set| set.origin),
                automatic_icon: resolved.automatic_set_icon(tools, key),
                own: key.is_own(),
                brushes: resolved.brushes_of(key).into(),
                show_under: own(key).and_then(|set| set.show_under),
                can_show_under: resolved.can_show_under(key),
            }).collect(),
            shown: resolved.shown_library,
            pinned: tools.pins.clone(),
        }
    }

    pub fn has_libraries(&self) -> bool { self.libraries.len() > 1 }
    pub fn set(&self, key: SetKey) -> Option<&LibrarySetDestination> { self.sets.iter().find(|set| set.key == key) }
    pub fn library(&self, key: LibraryKey) -> Option<&LibraryDestination> { self.libraries.iter().find(|library| library.key == key) }

    fn own_sets(&self, library: LibraryKey) -> impl Iterator<Item = &LibrarySetDestination> { self.sets.iter().filter(move |set| set.library == library && set.own) }
    pub fn delete_library(&self, library: LibraryKey) -> BrushLibraryAction {
        BrushLibraryAction::DeleteLibrary {
            library, sets: self.own_sets(library).map(|set| set.key).collect(), brushes: self.own_sets(library).flat_map(|set| set.brushes.iter().copied()).collect(),
        }
    }

    pub fn place_sets(&self, shown: &[SetKey], sets: Vec<SetKey>, over: SetKey, after: bool) -> Option<BrushLibraryAction> {
        let library = self.set(over)?.library;
        let index = |key| shown.iter().position(|&shown| shown == key);
        let gap = index(over)? + usize::from(after);
        let stays = match sets[..] {
            [set] => index(set).is_some_and(|from| gap == from || gap == from + 1) && self.set(set)?.library == library,
            _ => false,
        };
        let rest = self.sets.iter().skip_while(|row| row.key != over).skip(usize::from(after));
        let before = rest.take_while(|row| row.library == library).map(|row| row.key).find(|key| !sets.contains(key));
        (!stays).then_some(BrushLibraryAction::MoveSets { sets, library, before })
    }

    pub fn show_under(&self, sets: &[SetKey], tool: Option<Tool>) -> BrushLibraryAction {
        if let [set] = *sets { return BrushLibraryAction::ShowSetUnder { set, tool }; }
        BrushLibraryAction::Each { ops: sets.iter().map(|&set| BrushLibraryOp::ShowSetUnder { set, tool }).collect() }
    }

    pub fn title_menu(&self, loc: &Localizer) -> Option<ContextMenu> {
        let choice = |label: &str, library| ContextMenuItem::command(label.to_owned(), lib_action(BrushLibraryAction::ShowLibrary { library })).radio(self.shown == library);
        self.has_libraries().then(|| ContextMenu {
            title: loc.text(MessageId::BRUSH_LIBRARY_TITLE).to_string(),
            sections: vec![
                vec![choice(&loc.text(MessageId::BRUSH_LIBRARY_ALL_LIBRARIES), None)],
                self.libraries.iter().map(|library| choice(&library.label, Some(library.key))).collect(),
            ],
        })
    }

    pub fn library_menu(&self, key: LibraryKey, share_preferred: bool, loc: &Localizer) -> Option<ContextMenu> {
        let row = self.library(key).filter(|_| self.has_libraries())?;
        let export = if share_preferred { MessageId::GALLERY_ACTION_SHARE } else { MessageId::GALLERY_ACTION_EXPORT };
        let mut export = command(loc, export, BrushLibraryAction::RequestExport { target: BrushExportTarget::Library { library: key } });
        export.enabled = self.sets.iter().any(|set| set.library == key && !set.brushes.is_empty());
        let mut sections = vec![vec![command(loc, MessageId::BRUSH_MENU_RENAME, BrushLibraryAction::BeginRenameLibrary { library: key })], vec![export]];
        if !key.is_main() {
            let main = &self.library(LibraryKey::Main)?.label;
            let mut merge = ContextMenuItem::command(place_message(loc, MessageId::BRUSH_LIBRARY_MERGE_INTO, main), lib_action(BrushLibraryAction::MergeLibrary { library: key }));
            merge.enabled = self.own_sets(key).next().is_some();
            sections.push(vec![merge]);
            sections.push(vec![command(loc, MessageId::BRUSH_LIBRARY_DELETE_LIBRARY, self.delete_library(key))]);
        }
        Some(ContextMenu { title: row.label.to_string(), sections })
    }

    pub fn set_menu(&self, set: SetKey, share_preferred: bool, loc: &Localizer) -> Option<ContextMenu> {
        let row = self.set(set)?;
        let mut top = Vec::new();
        if row.own { top.extend([command(loc, MessageId::BRUSH_MENU_RENAME, BrushLibraryAction::BeginRenameSet { set }), icon_menu(row, loc)]); }
        top.push(command(loc, MessageId::BRUSH_LIBRARY_DUPLICATE_SET, BrushLibraryAction::DuplicateSet { set }));
        top.push(self.move_to_library(&[row], loc));
        if row.own { top.push(self.show_under_menu(&[row], loc)); }
        let mut export = export_menu(BrushExportTarget::Set { set }, share_preferred, loc);
        export.enabled = !row.brushes.is_empty();
        let mut sections = vec![top, vec![export]];
        if row.own { sections.push(vec![command(loc, MessageId::BRUSH_LIBRARY_DELETE_SET, BrushLibraryAction::DeleteSet { set, brushes: Arc::clone(&row.brushes) })]); }
        Some(ContextMenu { title: row.label.to_string(), sections })
    }

    pub fn sets_menu(&self, sets: &[SetKey], loc: &Localizer) -> ContextMenu {
        let rows: Vec<_> = sets.iter().filter_map(|&set| self.set(set)).collect();
        let own = rows.iter().all(|row| row.own);
        let name = counted(loc, MessageId::BRUSH_LIBRARY_COUNT_SETS, rows.len(), "title");
        let step = |message, op: fn(&LibrarySetDestination) -> BrushLibraryOp| ContextMenuItem::command(place_message(loc, message, &name), each(rows.iter().map(|&row| op(row))));
        let mut delete = step(MessageId::BRUSH_LIBRARY_STEP_DELETE, |row| BrushLibraryOp::DeleteSet { set: row.key, brushes: row.brushes.to_vec() });
        delete.enabled = own;
        let sections = vec![
            vec![step(MessageId::BRUSH_LIBRARY_STEP_DUPLICATE, |row| BrushLibraryOp::DuplicateSet { set: row.key }), self.move_to_library(&rows, loc), self.show_under_menu(&rows, loc)],
            vec![delete],
        ];
        ContextMenu { title: count_name(loc, MessageId::BRUSH_LIBRARY_COUNT_SETS, rows.len()).to_string(), sections }
    }

    pub fn brushes_menu(&self, rows: &[&LibraryBrushRow], loc: &Localizer) -> ContextMenu {
        let ids: Arc<[u32]> = rows.iter().map(|row| row.id).collect();
        let name = counted(loc, MessageId::BRUSH_LIBRARY_COUNT_BRUSHES, rows.len(), "title");
        let step = |message, op: fn(u32) -> BrushLibraryOp| ContextMenuItem::command(place_message(loc, message, &name), each(ids.iter().copied().map(op)));
        let pin = if rows.iter().all(|row| row.pinned) {
            step(MessageId::BRUSH_LIBRARY_UNPIN_SEVERAL, |id| BrushLibraryOp::SetPin { id, pinned: false })
        } else {
            step(MessageId::BRUSH_LIBRARY_PIN_SEVERAL, |id| BrushLibraryOp::SetPin { id, pinned: true })
        };
        let duplicate = step(MessageId::BRUSH_LIBRARY_STEP_DUPLICATE, |id| BrushLibraryOp::DuplicateBrush { id, save_as_new: false });
        let mut move_to_set = ContextMenuItem::command(
            place_message(loc, MessageId::BRUSH_LIBRARY_SEVERAL_TO_SET, &name), lib_action(BrushLibraryAction::OpenSetList { purpose: SetListPurpose::MoveBrushes { ids: Arc::clone(&ids) } }),
        );
        move_to_set.enabled = rows.iter().all(|row| row.set.is_some());
        let mut delete = step(MessageId::BRUSH_LIBRARY_STEP_DELETE, |id| BrushLibraryOp::DeleteBrush { id });
        delete.enabled = rows.iter().all(|row| row.own);
        let sections = vec![vec![pin, duplicate, move_to_set], vec![delete]];
        ContextMenu { title: count_name(loc, MessageId::BRUSH_LIBRARY_COUNT_BRUSHES, rows.len()).to_string(), sections }
    }

    pub fn brush_menu(&self, row: BrushMenuRow<'_>, share_preferred: bool, loc: &Localizer) -> ContextMenu {
        let id = row.id;
        let own = id >= crate::tools::OWN_BRUSH_FIRST;
        let step = |message, action| ContextMenuItem::command(loc.text(message).to_string(), UiAction::BrushSettings { action: BrushSettingsAction::Menu { id, action } });
        let pin = if self.pinned.contains(&id) {
            command(loc, MessageId::BRUSH_LIBRARY_UNPIN, BrushLibraryAction::UnpinBrush { id })
        } else {
            command(loc, MessageId::BRUSH_LIBRARY_PIN, BrushLibraryAction::PinBrush { id })
        };
        let move_to_set = || command(loc, MessageId::BRUSH_LIBRARY_MOVE_TO_SET, BrushLibraryAction::OpenSetList { purpose: SetListPurpose::MoveBrushes { ids: Arc::from([id]) } });
        let arrange = [
            Some(pin), Some(step(MessageId::BRUSH_MENU_DUPLICATE, BrushMenuAction::Duplicate)),
            row.changed.then(|| step(MessageId::BRUSH_SETTINGS_SAVE_AS_NEW, BrushMenuAction::SaveAsNew)),
            own.then(|| step(MessageId::BRUSH_MENU_RENAME, BrushMenuAction::Rename)), row.placed.then(move_to_set),
        ];
        let end = [
            row.changed.then(|| step(MessageId::BRUSH_SETTINGS_RESET, BrushMenuAction::Reset)),
            own.then(|| step(MessageId::BRUSH_MENU_DELETE, BrushMenuAction::Delete)),
        ];
        let mut sections = vec![
            vec![ContextMenuItem::command(CommandId::EditBrush.localized_label(loc).to_string(), row.edit)], arrange.into_iter().flatten().collect(),
            vec![export_menu(BrushExportTarget::Brush { id }, share_preferred, loc)], end.into_iter().flatten().collect(),
        ];
        sections.retain(|section| !section.is_empty());
        ContextMenu { title: row.label.to_owned(), sections }
    }

    pub fn tool_set_brush_menu(&self, item: &ToolSetItem, share_preferred: bool, loc: &Localizer) -> Option<ContextMenu> {
        let id = item.brush_preset_id()?;
        let edit = UiAction::BrushSettings { action: BrushSettingsAction::Menu { id, action: BrushMenuAction::Edit } };
        Some(self.brush_menu(BrushMenuRow { id, label: &item.label, changed: item.changed, placed: true, edit }, share_preferred, loc))
    }

    fn move_to_library(&self, rows: &[&LibrarySetDestination], loc: &Localizer) -> ContextMenuItem {
        let sets: Vec<_> = rows.iter().map(|row| row.key).collect();
        let label = |one, several| if let [_] = rows { loc.text(one).to_string() } else {
            place_message(loc, several, &counted(loc, MessageId::BRUSH_LIBRARY_COUNT_SETS, rows.len(), "title"))
        };
        let new_library = |label| ContextMenuItem::command(label, lib_action(BrushLibraryAction::NewLibrary { sets: sets.clone() }));
        if !self.has_libraries() { return new_library(label(MessageId::BRUSH_LIBRARY_MOVE_TO_NEW_LIBRARY, MessageId::BRUSH_LIBRARY_SEVERAL_TO_NEW_LIBRARY)); }
        let libraries = self.libraries.iter().map(|library| {
            let action = BrushLibraryAction::MoveSets { sets: sets.clone(), library: library.key, before: None };
            let mut item = ContextMenuItem::command(library.label.to_string(), lib_action(action));
            item.enabled = rows.iter().any(|row| row.library != library.key);
            item
        }).collect();
        ContextMenuItem::submenu(
            &label(MessageId::BRUSH_LIBRARY_MOVE_TO_LIBRARY, MessageId::BRUSH_LIBRARY_SEVERAL_TO_LIBRARY),
            vec![libraries, vec![new_library(loc.text(MessageId::BRUSH_LIBRARY_NEW_LIBRARY).to_string())]],
        )
    }

    fn show_under_menu(&self, rows: &[&LibrarySetDestination], loc: &Localizer) -> ContextMenuItem {
        let sets: Vec<_> = rows.iter().map(|row| row.key).collect();
        let choice = |tool: Option<Tool>| {
            let label = tool.map_or_else(|| loc.text(MessageId::SETTINGS_CURSOR_AUTOMATIC), |tool| library_tool_label(tool, loc));
            ContextMenuItem::command(label.to_string(), lib_action(self.show_under(&sets, tool))).radio(rows.iter().all(|row| row.show_under == tool))
        };
        let tools = BrushSetFamily::Drawing.tools().iter().map(|&tool| choice(Some(tool))).collect();
        let mut menu = ContextMenuItem::submenu(&loc.text(MessageId::BRUSH_LIBRARY_SHOW_UNDER), vec![vec![choice(None)], tools]);
        menu.enabled = rows.iter().all(|row| row.own && row.can_show_under);
        menu
    }

    pub(crate) fn set_rows(
        &self, words: &[&str], set: impl Fn(&LibrarySetDestination) -> Option<SetListRow>, choose_library: impl Fn(LibraryKey) -> Option<UiAction>,
    ) -> Vec<SetListRow> {
        let mut rows = Vec::new();
        for library in &self.libraries {
            let above = if self.has_libraries() { &*library.label } else { "" };
            let sets: Vec<_> = self.sets.iter().filter(|row| row.library == library.key && crate::search::found(words, [above, &*row.label])).filter_map(&set).collect();
            if self.has_libraries() && !sets.is_empty() {
                rows.push(SetListRow {
                    key: SetListKey::Library(library.key), label: Arc::clone(&library.label), place: None, icon: None, mark: RowMark::Plain,
                    enabled: true, action: choose_library(library.key),
                });
            }
            rows.extend(sets);
        }
        rows
    }

    pub(crate) fn move_list(&self, ids: &Arc<[u32]>, query: &str, resolved: &ResolvedLibrary, loc: &Localizer) -> SetListView {
        let source = ids.first().and_then(|&id| resolved.set_of(id)).filter(|&set| ids.iter().all(|&id| resolved.set_of(id) == Some(set)));
        let needle = crate::search::normalize(query);
        let mut rows = vec![SetListRow {
            key: SetListKey::NewSet, label: loc.text(MessageId::BRUSH_LIBRARY_NEW_SET), place: None, icon: Some("layer-plus-symbolic"),
            mark: RowMark::Plain, enabled: true, action: Some(lib_action(BrushLibraryAction::NewSetWith { ids: Arc::clone(ids) })),
        }];
        rows.extend(self.set_rows(&needle.split_whitespace().collect::<Vec<_>>(), |set| Some(SetListRow {
            enabled: source != Some(set.key),
            ..set.row(Some(lib_action(BrushLibraryAction::MoveBrushes { ids: Arc::clone(ids), destination: set.key, index: None })))
        }), |_| None));
        SetListView::new([MessageId::BRUSH_LIBRARY_MOVE_TO_SET, MessageId::BRUSH_LIBRARY_SEARCH_SETS, MessageId::BRUSH_LIBRARY_NO_SETS_MATCH], query, rows, loc)
    }
}

impl LibrarySetDestination {
    pub(crate) fn row(&self, action: Option<UiAction>) -> SetListRow {
        SetListRow { key: SetListKey::Set(self.key), label: Arc::clone(&self.label), place: None, icon: Some(self.icon), mark: RowMark::Plain, enabled: true, action }
    }
}
