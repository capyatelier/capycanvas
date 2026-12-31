use super::resolved::numbered_names;
use super::{default_set_order, library_tool, BrushSetFamily, LibraryKey, OwnLibrary, OwnSet, ResolvedLibrary, SetKey, MAX_RECENT_BRUSHES, SET_NAME_LIMIT};
use crate::localization::{Localizer, MessageId};
use crate::tools::{self, Tool, ToolGroup, ToolMemory};
use layer_core::authored::PortableId;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

fn move_in_filtered_order(full: &mut Vec<SetKey>, filtered: &[SetKey], set: SetKey, to_index: usize) -> Result<bool, String> {
    let from = filtered.iter().position(|&e| e == set).ok_or("Unknown brush set")?;
    let target = to_index.min(filtered.len().saturating_sub(1));
    if from == target { return Ok(false); }
    let anchor = filtered[target];
    full.retain(|&e| e != set);
    let pos = full.iter().position(|&e| e == anchor).ok_or("Unknown brush set")?;
    full.insert(if target < from { pos } else { pos + 1 }, set);
    Ok(true)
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
    pub fn own_brush_uid(&self, id: u32) -> Option<PortableId> { self.brushes.get(&id).map(|own| own.portable_id(id)) }
    pub fn own_set_uid(&self, id: u32) -> Option<PortableId> { self.sets.get(&id).and_then(|s| s.uid) }
    pub fn has_own_brush(&self, id: u32) -> bool { self.brushes.contains_key(&id) }
    pub fn has_own_set(&self, id: u32) -> bool { self.sets.contains_key(&id) }
    pub fn ensure_set_uid(&mut self, id: u32) -> Option<PortableId> { Some(*self.sets.get_mut(&id)?.uid.get_or_insert_with(PortableId::random)) }
    pub fn own_brush_uids(&self) -> impl Iterator<Item = (u32, PortableId)> + '_ {
        self.brushes.iter().map(|(&id, own)| (id, own.portable_id(id)))
    }
    pub fn own_set_uids(&self) -> impl Iterator<Item = (u32, PortableId)> + '_ {
        self.sets.iter().filter_map(|(&id, s)| s.uid.map(|uid| (id, uid)))
    }

    pub(crate) fn recents(&self, family: Option<BrushSetFamily>) -> &[u32] {
        if family == Some(BrushSetFamily::Eraser) && !self.eraser_recent.is_empty() { &self.eraser_recent } else { &self.recent }
    }

    pub(crate) fn brush_among(&self, resolved: &ResolvedLibrary, sets: &[SetKey], last: Option<u32>, recents: &[u32], fits: impl Fn(u32) -> bool) -> Option<(SetKey, u32)> {
        let set_of = |id: u32| resolved.set_of(id).filter(|set| sets.contains(set) && fits(id));
        let best = |set: SetKey| {
            let group = if let SetKey::Builtin(group) = set { Some(self.group(group)) } else { None };
            self.remembered_sets.get(&set).copied().into_iter().chain(group).chain(recents.iter().chain(resolved.brushes_of(set)).copied())
                .find(|&id| set_of(id) == Some(set)).map(|id| (set, id))
        };
        last.and_then(|id| Some((set_of(id)?, id)))
            .or_else(|| recents.iter().copied().find_map(set_of).and_then(best))
            .or_else(|| sets.iter().copied().find_map(best))
    }

    pub(crate) fn brush_in_shown_library(&self, resolved: &ResolvedLibrary, sets: &[SetKey], last: Option<u32>, fits: impl Fn(u32) -> bool) -> Option<u32> {
        self.brush_among(resolved, &resolved.in_library(sets, resolved.shown_library?), last, &self.recent, fits).map(|(_, id)| id)
    }

    pub fn brush_for_set_in(&self, resolved: &ResolvedLibrary, set: SetKey) -> Option<u32> {
        self.brush_among(resolved, &[set], None, &[], |_| true).map(|(_, id)| id)
    }

    pub fn resolve_set_activation_in(&self, resolved: &ResolvedLibrary, set: SetKey, l: &Localizer) -> Option<(u32, SetKey, Option<String>)> {
        if let Some(brush) = self.brush_for_set_in(resolved, set) { return Some((brush, set, None)); }
        let tool = resolved.primary_tool_of_set(set).or_else(|| match set {
            SetKey::Builtin(g) => Some(library_tool(g.tool())),
            SetKey::Own(_) => None,
        })?;
        let fallback_set = resolved.first_set_of(tool)?;
        let fallback_brush = self.brush_for_set_in(resolved, fallback_set)?;
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("set", resolved.set_label(self, set, l).to_string());
        args.set("fallback", resolved.set_label(self, fallback_set, l).to_string());
        Some((fallback_brush, fallback_set, Some(l.format(MessageId::BRUSH_LIBRARY_TILE_FALLBACK, &args))))
    }

    fn free_name(check: &crate::BrushNameCheck, stem: &str, l: &Localizer) -> String {
        let short: String = stem.chars().take(SET_NAME_LIMIT - 8).collect();
        crate::customization::unused_name(stem, |n| crate::color::numbered_name(l, &short, n), |name| check.error(name).is_none())
    }

    fn free_set_name(&self, stem: &str, library: LibraryKey, l: &Localizer) -> String {
        Self::free_name(&ResolvedLibrary::of(self).set_name_check(self, library, None, l), stem, l)
    }

    pub(crate) fn has_library(&self, library: LibraryKey) -> bool { library.own().is_none_or(|id| self.libraries.contains_key(&id)) }

    pub(crate) fn ordered_libraries(&self) -> Vec<LibraryKey> {
        let mut seen = BTreeSet::new();
        let mut order: Vec<_> = self.library_order.iter().copied().filter(|&library| self.has_library(library) && seen.insert(library)).collect();
        if seen.insert(LibraryKey::Main) { order.insert(0, LibraryKey::Main); }
        order.extend(self.libraries.keys().map(|&id| LibraryKey::Own(id)).filter(|&library| seen.insert(library)));
        order
    }

    pub(crate) fn write_library_order(&mut self, order: Vec<LibraryKey>) {
        self.library_order = if self.libraries.is_empty() { Vec::new() } else { order };
    }

    pub(crate) fn put_in_library(&mut self, set: SetKey, library: LibraryKey) {
        match library.own().filter(|id| self.libraries.contains_key(id)) {
            Some(id) => { self.set_libraries.insert(set, id); }
            None => { self.set_libraries.remove(&set); }
        }
    }

    pub(crate) fn add_library(&mut self, name: String) -> LibraryKey {
        let (id, mut order) = (PortableId::random(), self.ordered_libraries());
        self.libraries.insert(id, OwnLibrary { name });
        order.insert(order.iter().position(|library| library.is_main()).unwrap_or_default(), LibraryKey::Own(id));
        self.write_library_order(order);
        LibraryKey::Own(id)
    }

    pub(super) fn new_library(&mut self, l: &Localizer) -> LibraryKey {
        let check = ResolvedLibrary::of(self).library_name_check(self, None, l);
        self.add_library(Self::free_name(&check, &l.text(MessageId::BRUSH_LIBRARY_NEW_LIBRARY), l))
    }

    fn remove_library(&mut self, id: PortableId) {
        self.libraries.remove(&id);
        self.write_library_order(self.ordered_libraries());
    }

    pub(super) fn rename_library(&mut self, library: LibraryKey, name: &str, l: &Localizer) -> Result<(), String> {
        let resolved = ResolvedLibrary::of(self);
        if !resolved.has_library(library) { return Err("Unknown brush library".into()); }
        let name = name.trim();
        if let Some(err) = resolved.library_name_check(self, Some(library), l).error(name) { return Err(err.to_owned()); }
        match library {
            LibraryKey::Main => self.main_library_name = Some(name.to_owned()).filter(|name| **name != *l.text(MessageId::BRUSH_LIBRARY_MAIN_NAME)),
            LibraryKey::Own(id) => { self.libraries.insert(id, OwnLibrary { name: name.into() }); }
        }
        Ok(())
    }

    pub(super) fn reorder_library(&mut self, library: LibraryKey, to_index: usize) -> Result<bool, String> {
        let mut order = self.ordered_libraries();
        let from = order.iter().position(|&other| other == library).ok_or("Unknown brush library")?;
        let to = to_index.min(order.len() - 1);
        if from == to { return Ok(false); }
        order.remove(from);
        order.insert(to, library);
        self.write_library_order(order);
        Ok(true)
    }

    pub(crate) fn move_sets(&mut self, sets: &[SetKey], library: LibraryKey, before: Option<SetKey>, l: &Localizer) -> Result<Vec<SetKey>, String> {
        let resolved = ResolvedLibrary::of(self);
        if !resolved.has_library(library) { return Err("Unknown brush library".into()); }
        let moving: HashSet<SetKey> = sets.iter().copied().collect();
        let moved: Vec<SetKey> = resolved.grouped_sets().into_iter().filter(|set| moving.contains(set)).collect();
        let shown = resolved.sets_of_library(library);
        let next = shown.iter().skip_while(|&&set| Some(set) != before).find(|&set| !moving.contains(set));
        let mut order: Vec<SetKey> = resolved.all_sets().iter().copied().filter(|set| !moving.contains(set)).collect();
        let at = next.and_then(|next| order.iter().position(|set| set == next)).unwrap_or(order.len());
        order.splice(at..at, moved.iter().copied());
        let arriving: BTreeSet<SetKey> = moved.iter().copied().filter(|&set| resolved.library_of(set) != library).collect();
        if arriving.is_empty() && resolved.in_library(&order, library) == shown { return Ok(Vec::new()); }
        for &set in &arriving { self.put_in_library(set, library); }
        self.write_set_order(order);
        if !arriving.is_empty() { self.number_taken_names(&ResolvedLibrary::of(self), library, &arriving, l); }
        Ok(moved)
    }

    pub(crate) fn number_taken_names(&mut self, resolved: &ResolvedLibrary, library: LibraryKey, arriving: &BTreeSet<SetKey>, l: &Localizer) {
        let rows = resolved.sets_of_library(library).iter().map(|&set| (set, resolved.set_label(self, set, l), set.is_own())).collect();
        for (set, name) in numbered_names(rows, |set| arriving.contains(set)) {
            if let SetKey::Own(id) = set && let Some(own) = self.sets.get_mut(&id) { own.name = name; }
        }
    }

    fn number_taken_brush_names(&mut self, set: SetKey, arriving: &HashSet<u32>, l: &Localizer) {
        if arriving.is_empty() { return; }
        let brushes = self.members.get(&set).into_iter().flatten();
        let rows = brushes.filter_map(|&id| Some((id, self.label(id, l)?, self.brushes.contains_key(&id)))).collect();
        for (id, name) in numbered_names(rows, |id| arriving.contains(id)) {
            let Some(own) = self.brushes.get_mut(&id).filter(|own| own.name != name) else { continue };
            (own.name, own.generation) = (name, own.generation.wrapping_add(1));
        }
    }

    pub(super) fn merge_library(&mut self, library: LibraryKey, l: &Localizer) -> Result<Vec<SetKey>, String> {
        let id = library.own().ok_or("The main brush library stays")?;
        let sets = ResolvedLibrary::of(self).library_sets.remove(&library).ok_or("Unknown brush library")?;
        let moved = self.move_sets(&sets, LibraryKey::Main, None, l)?;
        self.remove_library(id);
        Ok(moved)
    }

    pub(super) fn delete_library(&mut self, library: LibraryKey, l: &Localizer) -> Result<Vec<u32>, String> {
        let own: Vec<SetKey> = ResolvedLibrary::of(self).sets_of_library(library).iter().copied().filter(|set| set.is_own() && !library.is_main()).collect();
        let deleted = self.delete_sets(&own, l)?;
        self.merge_library(library, l)?;
        Ok(deleted)
    }

    pub(crate) fn write_set_order(&mut self, list: Vec<SetKey>) {
        if list == default_set_order(self) {
            self.set_order.clear();
        } else {
            self.set_order = list;
        }
    }

    pub fn new_set(&mut self, tool: Tool, library: LibraryKey, l: &Localizer) -> Result<SetKey, String> {
        let tool = library_tool(tool);
        let library = Some(library).filter(|&library| self.has_library(library)).unwrap_or_default();
        let name = self.free_set_name(&l.text(MessageId::BRUSH_LIBRARY_NEW_SET), library, l);
        let id = self.alloc_set_id()?;
        let key = SetKey::Own(id);
        self.sets.insert(id, OwnSet { id, tool, show_under: None, name, origin: None, uid: None, generation: 0 });
        if !self.set_order.is_empty() {
            self.set_order.push(key);
        }
        self.put_in_library(key, library);
        self.members.insert(key, Vec::new());
        Ok(key)
    }

    pub fn rename_set(&mut self, set: SetKey, name: &str, l: &Localizer) -> Result<(), String> {
        let SetKey::Own(id) = set else { return Err("Built-in brush sets keep their name".into()); };
        if !self.sets.contains_key(&id) { return Err("Unknown brush set".into()); }
        let trimmed = name.trim();
        let resolved = ResolvedLibrary::of(self);
        if let Some(err) = resolved.set_name_check(self, resolved.library_of(set), Some(set), l).error(trimmed) {
            return Err(err.to_owned());
        }
        if let Some(own) = self.sets.get_mut(&id) { own.name = trimmed.into(); }
        Ok(())
    }

    pub(super) fn set_set_icon(&mut self, set: SetKey, icon: Option<ToolGroup>) -> Result<bool, String> {
        let SetKey::Own(id) = set else { return Err("Built-in brush sets keep their icon".into()); };
        let own = self.sets.get_mut(&id).ok_or("Unknown brush set")?;
        Ok(std::mem::replace(&mut own.origin, icon) != icon)
    }

    pub fn show_set_under(&mut self, set: SetKey, tool: Option<Tool>) -> Result<bool, String> {
        let resolved = ResolvedLibrary::of(self);
        if !resolved.can_show_under(set) || tool.is_some_and(|tool| !BrushSetFamily::Drawing.tools().contains(&tool)) {
            return Err("This brush set cannot be shown under that tool".into());
        }
        let SetKey::Own(id) = set else { return Ok(false) };
        let own = self.sets.get_mut(&id).ok_or("Unknown brush set")?;
        if own.show_under == tool { return Ok(false); }
        own.show_under = tool;
        if let Some(brush) = self.drawing.filter(|&brush| resolved.set_of(brush) == Some(set))
            && let Some(tool) = ResolvedLibrary::of(self).brush_memory_tool(self, brush)
        {
            self.tools.insert(tool, brush);
        }
        self.reconcile_remembered();
        Ok(true)
    }

    pub fn duplicate_set(&mut self, set: SetKey, l: &Localizer) -> Result<SetKey, String> {
        let resolved = ResolvedLibrary::of(self);
        let tool = resolved.primary_tool_of_set(set).ok_or("Unknown brush set")?;
        let (origin, show_under) = match set { SetKey::Builtin(g) => (Some(g), None), SetKey::Own(id) => self.sets.get(&id).map_or((None, None), |s| (s.origin, s.show_under)) };
        let mut args = fluent_bundle::FluentArgs::new();
        args.set("name", resolved.set_label(self, set, l).chars().take(SET_NAME_LIMIT - 5).collect::<String>());
        let stem: String = l.format(MessageId::WORKSPACE_COPY_NAME, &args).chars().take(SET_NAME_LIMIT).collect();
        let library = resolved.library_of(set);
        let name = self.free_set_name(&stem, library, l);
        let id = self.alloc_set_id()?;
        let new_key = SetKey::Own(id);
        self.sets.insert(id, OwnSet { id, tool, show_under, name, origin, uid: None, generation: 0 });
        let mut order = resolved.all_sets().to_vec();
        let insert_at = order.iter().position(|&e| e == set).map_or(order.len(), |i| i + 1);
        order.insert(insert_at, new_key);
        self.write_set_order(order);
        self.put_in_library(new_key, library);
        let copied = self.make_copies(&resolved, resolved.brushes_of(set), new_key, l)?;
        self.members.insert(new_key, copied);
        Ok(new_key)
    }

    pub(crate) fn delete_sets(&mut self, sets: &[SetKey], l: &Localizer) -> Result<Vec<u32>, String> {
        let resolved = ResolvedLibrary::of(self);
        if sets.iter().any(|set| !set.is_own()) { return Err("Built-in brush sets cannot be deleted".into()); }
        if sets.iter().any(|&set| !resolved.has_set(set)) { return Err("Unknown brush set".into()); }
        let (own, app): (Vec<u32>, Vec<u32>) = sets.iter().flat_map(|&set| resolved.brushes_of(set)).partition(|id| self.brushes.contains_key(id));
        self.delete_brushes(&resolved, &own);
        let mut returned: BTreeMap<SetKey, HashSet<u32>> = BTreeMap::new();
        for brush_id in app {
            let home = SetKey::Builtin(tools::group(brush_id));
            if let Some(list) = self.members.get_mut(&home) && !list.contains(&brush_id) {
                list.push(brush_id);
                self.bump_set_generation(home);
                returned.entry(home).or_default().insert(brush_id);
            }
        }
        for (home, brushes) in returned { self.number_taken_brush_names(home, &brushes, l); }
        for &set in sets {
            let SetKey::Own(id) = set else { continue };
            if let Some(removed) = self.sets.remove(&id) { self.record_set_tombstone(id, removed.uid); }
            self.members.remove(&set);
            self.remembered_sets.remove(&set);
            self.set_libraries.remove(&set);
        }
        let gone: HashSet<SetKey> = sets.iter().copied().collect();
        self.set_order.retain(|set| !gone.contains(set));
        self.reconcile_remembered();
        Ok(own)
    }

    pub fn step_set(&mut self, set: SetKey, delta: i32) -> Result<bool, String> {
        self.step_set_scoped(set, delta, None, None)
    }

    pub(crate) fn step_set_scoped(
        &mut self,
        set: SetKey,
        delta: i32,
        family: Option<BrushSetFamily>,
        tool: Option<Tool>,
    ) -> Result<bool, String> {
        let resolved = ResolvedLibrary::of(self);
        let Some(filtered) = resolved.movable_sets_for(set, family, tool)? else { return Ok(false); };
        let from = filtered.iter().position(|&e| e == set).ok_or("Unknown brush set")?;
        let target = (from as isize + delta as isize).clamp(0, filtered.len().saturating_sub(1) as isize) as usize;
        let mut full = resolved.all_sets().to_vec();
        let moved = move_in_filtered_order(&mut full, &filtered, set, target)?;
        if moved { self.write_set_order(full); }
        Ok(moved)
    }

    pub fn move_brushes(&mut self, ids: &[u32], destination: SetKey, index: Option<usize>, l: &Localizer) -> Result<Vec<u32>, String> {
        self.move_brushes_scoped(ids, destination, index, None, l)
    }

    pub(crate) fn move_brushes_scoped(&mut self, ids: &[u32], destination: SetKey, index: Option<usize>, family: Option<BrushSetFamily>, l: &Localizer) -> Result<Vec<u32>, String> {
        let resolved = ResolvedLibrary::of(self);
        let mut unique = resolved.brushes_to_send(ids, destination)?;
        if index.is_none() { unique.retain(|&id| resolved.set_of(id) != Some(destination)); }
        if unique.is_empty() { return Ok(unique); }
        let moving: HashSet<u32> = unique.iter().copied().collect();
        if let Some(index) = index && unique.iter().all(|&id| resolved.set_of(id) == Some(destination)) {
            let above: HashSet<u32> = resolved.brushes_of(destination).iter().take(index).copied().collect();
            return Ok(self.reorder_shown(&resolved, destination, family, &unique, |shown| {
                let at = shown.iter().filter(|id| above.contains(id) && !moving.contains(id)).count();
                shown.retain(|id| !moving.contains(id));
                shown.splice(at..at, unique.iter().copied());
            }));
        }
        let sources: BTreeSet<SetKey> = unique.iter().filter_map(|&id| resolved.set_of(id)).collect();
        for src in &sources {
            if *src != destination {
                let mut list = resolved.brushes_of(*src).to_vec();
                list.retain(|id| !moving.contains(id));
                self.members.insert(*src, list);
                self.bump_set_generation(*src);
            }
        }
        let mut dest = resolved.brushes_of(destination).to_vec();
        let insert_at = index.map_or(dest.len(), |i| i.min(dest.len()));
        let removed = dest.iter().take(insert_at).filter(|id| moving.contains(id)).count();
        dest.retain(|id| !moving.contains(id));
        let final_at = insert_at.saturating_sub(removed).min(dest.len());
        dest.splice(final_at..final_at, unique.iter().copied());
        self.members.insert(destination, dest);
        self.bump_set_generation(destination);
        self.number_taken_brush_names(destination, &unique.iter().copied().filter(|&id| resolved.set_of(id) != Some(destination)).collect(), l);
        self.reconcile_remembered();
        Ok(unique)
    }

    pub fn copy_brushes(&mut self, ids: &[u32], destination: SetKey, index: Option<usize>, l: &Localizer) -> Result<Vec<u32>, String> {
        let resolved = ResolvedLibrary::of(self);
        let unique = resolved.brushes_to_send(ids, destination)?;
        if unique.is_empty() { return Ok(unique); }
        let mut dest = resolved.brushes_of(destination).to_vec();
        let insert_at = index.map_or(dest.len(), |i| i.min(dest.len()));
        let created = self.make_copies(&resolved, &unique, destination, l)?;
        dest.splice(insert_at..insert_at, created.iter().copied());
        self.members.insert(destination, dest);
        Ok(created)
    }

    pub(crate) fn reorder_brush_scoped(&mut self, id: u32, set: SetKey, to_index: usize, family: Option<BrushSetFamily>) -> Result<Vec<u32>, String> {
        let resolved = ResolvedLibrary::of(self);
        if !resolved.brushes_of_in_family(set, family).contains(&id) { return Err("Brush is not in that set".into()); }
        Ok(self.reorder_shown(&resolved, set, family, &[id], |shown| {
            shown.retain(|&other| other != id);
            shown.insert(to_index.min(shown.len()), id);
        }))
    }

    fn reorder_shown(&mut self, resolved: &ResolvedLibrary, set: SetKey, family: Option<BrushSetFamily>, moving: &[u32], arrange: impl FnOnce(&mut Vec<u32>)) -> Vec<u32> {
        let before = resolved.brushes_of(set);
        let mut shown = resolved.brushes_of_in_family(set, family);
        let places: Vec<usize> = shown.iter().filter_map(|id| before.iter().position(|other| other == id)).collect();
        arrange(&mut shown);
        let mut list = before.to_vec();
        for (place, id) in places.into_iter().zip(shown) { list[place] = id; }
        let around = |list: &[u32]| list.iter().copied().filter(|id| !moving.contains(id)).collect::<Vec<_>>();
        let moved = if around(before) == around(&list) && list != before { moving.to_vec() } else {
            before.iter().zip(&list).filter(|(was, id)| was != id).map(|(_, &id)| id).collect()
        };
        if moved.is_empty() { return moved; }
        self.members.insert(set, list);
        self.bump_set_generation(set);
        moved
    }

    pub(crate) fn step_brushes_scoped(&mut self, ids: &[u32], set: SetKey, delta: i32, family: Option<BrushSetFamily>) -> Result<Vec<u32>, String> {
        let resolved = ResolvedLibrary::of(self);
        Ok(self.reorder_shown(&resolved, set, family, ids, |shown| {
            if delta < 0 {
                for i in 1..shown.len() { if ids.contains(&shown[i]) && !ids.contains(&shown[i - 1]) { shown.swap(i - 1, i); } }
            } else if delta > 0 {
                for i in (1..shown.len()).rev() { if ids.contains(&shown[i - 1]) && !ids.contains(&shown[i]) { shown.swap(i - 1, i); } }
            }
        }))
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

    pub(crate) fn reconcile_remembered(&mut self) {
        let resolved = ResolvedLibrary::of(self);
        let mut tools_map = std::mem::take(&mut self.tools);
        tools_map.retain(|&t, &mut id| self.valid_tool_brush_in(&resolved, t, id));
        self.tools = tools_map;
        let mut groups_map = std::mem::take(&mut self.groups);
        groups_map.retain(|&g, &mut id| self.effective_set(&resolved, id) == Some(SetKey::Builtin(g)));
        self.groups = groups_map;
        let mut sets_map = std::mem::take(&mut self.remembered_sets);
        sets_map.retain(|&s, &mut id| self.effective_set(&resolved, id) == Some(s));
        self.remembered_sets = sets_map;
        self.drawing = self.drawing.filter(|&id| resolved.brush_family(self, id) == Some(BrushSetFamily::Drawing));
        self.sculpt = self.sculpt.filter(|&id| resolved.brush_family(self, id) == Some(BrushSetFamily::Sculpt));
        self.prune_eraser_state(false);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BrushFace { pub label: String, pub icon: &'static str, pub base: u32, pub tool: Tool, pub set: SetKey }

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SetFace { pub label: String, pub icon: &'static str, pub fallback_reason: Option<String> }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct LibraryFaces {
    pub revision: u64,
    pub active_set: Option<SetKey>,
    pub resolved: Arc<ResolvedLibrary>,
    pub brushes: BTreeMap<u32, BrushFace>,
    pub deleted_bases: BTreeMap<u32, u32>,
    pub sets: BTreeMap<SetKey, SetFace>,
    pub destinations: Arc<crate::LibraryDestinations>,
}

impl LibraryFaces {
    pub fn brush_face(&self, id: u32) -> Option<&BrushFace> {
        self.brushes.get(&id).or_else(|| self.deleted_bases.get(&id).and_then(|base| self.brushes.get(base)))
    }
    pub fn fallback_brush(&self, id: u32) -> Option<u32> {
        self.brushes.contains_key(&id).then_some(id)
            .or_else(|| self.deleted_bases.get(&id).copied())
            .or_else(|| tools::preset(id).is_ok().then_some(id))
    }
    pub fn brush_family(&self, id: u32, fallback_tool: Tool) -> Option<BrushSetFamily> {
        match self.brush_face(id) {
            Some(face) => self.resolved.brush_family_for(face.set, face.tool),
            None => BrushSetFamily::of_tool(fallback_tool),
        }
    }
    pub fn brush_memory_tool(&self, id: u32, fallback_tool: Tool) -> Tool {
        match self.brush_face(id) {
            Some(face) => self.resolved.brush_memory_tool_for(face.set, face.tool).unwrap_or(face.tool),
            None => fallback_tool,
        }
    }
    pub fn build(tools: &ToolMemory, active_brush: u32, l: &Localizer, prev: &Self) -> Self {
        let resolved = ResolvedLibrary::of(tools);
        let active_set = tools.effective_set(&resolved, active_brush);
        let deleted_bases = tools.deleted.clone();
        let brushes: BTreeMap<_, _> = resolved.brush_set.iter().map(|(&id, &set)| {
            let base = tools.base_id(id);
            let tool = tools.operation_tool(id).unwrap_or_else(|_| tools::tool(base));
            let label = tools.label(id, l).unwrap_or_default().to_string();
            (id, BrushFace { label, icon: tools::icon(base), base, tool, set })
        }).collect();
        let sets: BTreeMap<_, _> = resolved.set_primary_tool.keys().map(|&set| {
            let fallback_reason = resolved.brushes_of(set).is_empty()
                .then(|| tools.resolve_set_activation_in(&resolved, set, l).and_then(|(_, _, r)| r))
                .flatten();
            (set, SetFace { label: resolved.set_label(tools, set, l).to_string(), icon: resolved.set_icon(tools, set), fallback_reason })
        }).collect();
        let destinations = Arc::new(crate::LibraryDestinations::of(tools, &resolved, l));
        let revision = if brushes != prev.brushes || sets != prev.sets || deleted_bases != prev.deleted_bases
            || resolved.eraser_eligible != prev.resolved.eraser_eligible || resolved.set_tools != prev.resolved.set_tools
        {
            prev.revision.wrapping_add(1)
        } else { prev.revision };
        Self { revision, active_set, resolved: Arc::new(resolved), brushes, deleted_bases, sets, destinations }
    }
}
