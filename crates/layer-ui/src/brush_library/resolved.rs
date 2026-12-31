use super::{default_set_order, library_tool, library_tool_icon, BrushSetFamily, LibraryKey, RowPlace, SetKey, ERASER_HOME, LIBRARY_TOOLS, MAX_RECENT_BRUSHES, OWN_SET_FIRST, SET_NAME_LIMIT};
use crate::localization::{Localizer, MessageId};
use crate::tools::{self, Tool, ToolGroup, ToolMemory, OWN_BRUSH_FIRST};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

const DRAWING_TIE_ORDER: [Tool; 4] = [Tool::Brush, Tool::Pen, Tool::Pencil, Tool::Airbrush];
const NON_DRAWING_TOOLS: [Tool; 4] = [Tool::Blend, Tool::Liquify, Tool::Clone, Tool::Eraser];

fn compute_own_set_tools(memory: &ToolMemory, members: &[u32], fallback_tool: Tool, show_under: Option<Tool>) -> (Vec<Tool>, Tool) {
    let fallback = show_under.unwrap_or_else(|| library_tool(fallback_tool));
    if members.is_empty() {
        return (vec![fallback], fallback);
    }
    let mut counts: BTreeMap<Tool, usize> = BTreeMap::new();
    for &brush_id in members {
        let op_tool = memory.operation_tool(brush_id).unwrap_or_else(|_| tools::tool(memory.base_id(brush_id)));
        *counts.entry(library_tool(op_tool)).or_insert(0) += 1;
    }
    let mut tools_list = Vec::new();
    let mut drawing_total = 0usize;
    let mut best_drawing: Option<(Tool, usize)> = None;
    for &tool in &DRAWING_TIE_ORDER {
        let count = counts.get(&tool).copied().unwrap_or(0);
        if count == 0 { continue; }
        drawing_total += count;
        if best_drawing.is_none_or(|(_, best)| count > best) {
            best_drawing = Some((tool, count));
        }
    }
    let best_drawing = best_drawing.map(|(tool, count)| (show_under.unwrap_or(tool), count));
    if let Some((dom_drawing, _)) = best_drawing {
        tools_list.push(dom_drawing);
    }
    let mut best_other: Option<(Tool, usize)> = None;
    for &tool in &NON_DRAWING_TOOLS {
        let count = counts.get(&tool).copied().unwrap_or(0);
        if count == 0 { continue; }
        tools_list.push(tool);
        if best_other.is_none_or(|(_, best)| count > best) {
            best_other = Some((tool, count));
        }
    }
    let primary = match (best_drawing, best_other) {
        (Some((dt, _)), Some((ot, oc))) => if drawing_total >= oc { dt } else { ot },
        (Some((dt, _)), None) => dt,
        (None, Some((ot, _))) => ot,
        (None, None) => fallback,
    };
    (tools_list, primary)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedLibrary {
    pub all_sets: Vec<SetKey>,
    pub libraries: Vec<LibraryKey>,
    pub library_sets: BTreeMap<LibraryKey, Vec<SetKey>>,
    pub set_library: BTreeMap<SetKey, LibraryKey>,
    pub folded_libraries: BTreeSet<LibraryKey>,
    pub shown_library: Option<LibraryKey>,
    pub family_sets: BTreeMap<BrushSetFamily, Vec<SetKey>>,
    pub tool_sets: BTreeMap<Tool, Vec<SetKey>>,
    pub set_tools: BTreeMap<SetKey, Vec<Tool>>,
    pub set_primary_tool: BTreeMap<SetKey, Tool>,
    pub set_brushes: BTreeMap<SetKey, Vec<u32>>,
    pub brush_set: BTreeMap<u32, SetKey>,
    pub eraser_eligible: BTreeSet<u32>,
    pub has_custom_order: bool,
}

impl ResolvedLibrary {
    pub fn of(memory: &ToolMemory) -> Self {
        let mut resolved = Self {
            has_custom_order: !memory.set_order.is_empty(),
            ..Self::default()
        };
        let mut known = BTreeSet::new();
        for group in ToolGroup::ALL { known.insert(SetKey::Builtin(group)); }
        for &id in memory.sets.keys() {
            if (OWN_SET_FIRST..u32::MAX).contains(&id) { known.insert(SetKey::Own(id)); }
        }
        let mut seen = BTreeSet::new();
        for &key in &memory.set_order {
            if known.contains(&key) && seen.insert(key) {
                resolved.all_sets.push(key);
            }
        }
        for key in default_set_order(memory) {
            if seen.insert(key) {
                resolved.all_sets.push(key);
            }
        }
        for &set in &resolved.all_sets {
            resolved.set_brushes.entry(set).or_default();
        }
        resolved.place_libraries(memory);
        let mut assigned = BTreeSet::new();
        for &set in &resolved.all_sets {
            let Some(custom) = memory.members.get(&set) else { continue };
            let list = resolved.set_brushes.entry(set).or_default();
            for &brush_id in custom {
                if memory.exists(brush_id) && (matches!(set, SetKey::Own(_)) || !tools::is_retired(brush_id)) && assigned.insert(brush_id) {
                    list.push(brush_id);
                    resolved.brush_set.insert(brush_id, set);
                }
            }
        }
        for brush_id in tools::brush_ids() {
            let home = SetKey::Builtin(tools::group(brush_id));
            if assigned.insert(brush_id) {
                resolved.set_brushes.entry(home).or_default().push(brush_id);
                resolved.brush_set.insert(brush_id, home);
            }
        }
        for (&brush_id, own) in &memory.brushes {
            if brush_id < OWN_BRUSH_FIRST || assigned.contains(&brush_id) { continue; }
            let Ok(base) = tools::preset(own.known_base()) else { continue };
            let home = SetKey::Builtin(tools::group(base as u32));
            let target = own.original.and_then(|o| resolved.brush_set.get(&o).copied()).unwrap_or(home);
            let list = resolved.set_brushes.entry(target).or_default();
            let pos = own.original.and_then(|o| list.iter().position(|&id| id == o)).map_or(list.len(), |i| i + 1);
            list.insert(pos, brush_id);
            assigned.insert(brush_id);
            resolved.brush_set.insert(brush_id, target);
        }
        for tool in LIBRARY_TOOLS {
            resolved.tool_sets.entry(tool).or_default();
        }
        for family in BrushSetFamily::ALL {
            resolved.family_sets.entry(family).or_default();
        }
        for set in resolved.grouped_sets() {
            let (tools_list, primary) = match set {
                SetKey::Builtin(group) => {
                    let t = library_tool(group.tool());
                    (vec![t], t)
                }
                SetKey::Own(id) => {
                    let (fallback, show_under) = memory.sets.get(&id).map_or((Tool::Brush, None), |s| (s.tool, s.show_under));
                    let members = resolved.set_brushes.get(&set).map_or(&[][..], Vec::as_slice);
                    compute_own_set_tools(memory, members, fallback, show_under)
                }
            };
            for &t in &tools_list {
                resolved.tool_sets.entry(t).or_default().push(set);
            }
            for family in BrushSetFamily::ALL {
                if tools_list.iter().any(|&t| BrushSetFamily::of_tool(t) == Some(family)) {
                    resolved.family_sets.entry(family).or_default().push(set);
                }
            }
            resolved.set_primary_tool.insert(set, primary);
            resolved.set_tools.insert(set, tools_list);
        }
        for &brush_id in resolved.brush_set.keys() {
            if memory.can_erase(brush_id) {
                resolved.eraser_eligible.insert(brush_id);
            }
        }
        let mut eraser_sets = Vec::new();
        for &library in &resolved.libraries {
            if library == resolved.library_of(ERASER_HOME) { eraser_sets.push(ERASER_HOME); }
            for &set in resolved.sets_of_library(library).iter().filter(|&&set| set != ERASER_HOME) {
                let members = resolved.brushes_of(set);
                let has_eligible = members.iter().any(|id| resolved.eraser_eligible.contains(id));
                let empty_own_eraser = members.is_empty()
                    && matches!(set, SetKey::Own(id) if memory.sets.get(&id).is_some_and(|s| s.tool == Tool::Eraser));
                if has_eligible || empty_own_eraser { eraser_sets.push(set); }
            }
        }
        resolved.family_sets.insert(BrushSetFamily::Eraser, eraser_sets);
        resolved
    }

    fn place_libraries(&mut self, memory: &ToolMemory) {
        let live = |library: &LibraryKey| memory.has_library(*library);
        self.libraries = memory.ordered_libraries();
        self.library_sets = self.libraries.iter().map(|&library| (library, Vec::new())).collect();
        for &set in &self.all_sets {
            let library = memory.set_libraries.get(&set).map(|&id| LibraryKey::Own(id)).filter(live).unwrap_or_default();
            self.library_sets.entry(library).or_default().push(set);
            self.set_library.insert(set, library);
        }
        if self.has_libraries() {
            self.folded_libraries = memory.folded_libraries.iter().copied().filter(live).collect();
            self.shown_library = memory.shown_library.filter(live);
        }
    }

    pub fn has_libraries(&self) -> bool { self.libraries.len() > 1 }
    pub fn has_library(&self, library: LibraryKey) -> bool { self.library_sets.contains_key(&library) }
    pub fn library_of(&self, set: SetKey) -> LibraryKey { self.set_library.get(&set).copied().unwrap_or_default() }
    pub fn shows_library_of(&self, set: SetKey) -> bool { self.shown_library.is_none_or(|shown| shown == self.library_of(set)) }
    pub fn sets_of_library(&self, library: LibraryKey) -> &[SetKey] { self.library_sets.get(&library).map_or(&[], Vec::as_slice) }
    pub fn in_library(&self, sets: &[SetKey], library: LibraryKey) -> Vec<SetKey> {
        sets.iter().copied().filter(|&set| self.library_of(set) == library).collect()
    }
    pub(crate) fn grouped_sets(&self) -> Vec<SetKey> {
        self.libraries.iter().flat_map(|&library| self.sets_of_library(library)).copied().collect()
    }
    pub fn library_label(&self, memory: &ToolMemory, library: LibraryKey, l: &Localizer) -> Arc<str> {
        let chosen = match library {
            LibraryKey::Main => memory.main_library_name.as_deref(),
            LibraryKey::Own(id) => memory.libraries.get(&id).map(|own| own.name.as_str()),
        };
        chosen.map_or_else(|| l.text(MessageId::BRUSH_LIBRARY_MAIN_NAME), Arc::from)
    }
    pub fn place(&self, memory: &ToolMemory, set: SetKey, l: &Localizer) -> RowPlace {
        let (label, library) = (self.set_label(memory, set, l), self.library_of(set));
        let full: Arc<str> = if self.has_libraries() { format!("{label} · {}", self.library_label(memory, library, l)).into() } else { Arc::clone(&label) };
        RowPlace { shown: [Arc::clone(if library.is_main() { &label } else { &full }), label], full }
    }
    pub(crate) fn library_place(&self, memory: &ToolMemory, set: SetKey, l: &Localizer) -> Option<RowPlace> {
        let library = self.library_of(set);
        let full = self.library_label(memory, library, l);
        let shown = if library.is_main() { Arc::default() } else { Arc::clone(&full) };
        self.has_libraries().then(|| RowPlace { shown: [Arc::clone(&shown), shown], full })
    }
    pub(crate) fn named_brushes(&self, memory: &ToolMemory, words: &[&str], set: SetKey, l: &Localizer) -> (bool, Vec<u32>) {
        let location = crate::search::normalize(&self.place(memory, set, l).full);
        let missing: Vec<_> = words.iter().copied().filter(|word| !location.contains(word)).collect();
        let words = if missing.is_empty() { words } else { &missing };
        let named = |id: &u32| memory.label(*id, l).is_some_and(|label| crate::search::found(words, [&*label]));
        (missing.is_empty(), self.brushes_of(set).iter().copied().filter(named).collect())
    }
    pub fn library_name_check(&self, memory: &ToolMemory, exclude: Option<LibraryKey>, l: &Localizer) -> crate::BrushNameCheck {
        let taken = self.libraries.iter().copied()
            .filter(|&library| Some(library) != exclude)
            .map(|library| self.library_label(memory, library, l).to_lowercase()).collect();
        name_check(taken, l.text(MessageId::BRUSH_LIBRARY_LIBRARY_NAME_TAKEN), l)
    }

    pub fn all_sets(&self) -> &[SetKey] { &self.all_sets }
    pub fn has_set(&self, set: SetKey) -> bool { self.set_primary_tool.contains_key(&set) }
    pub fn sets_of(&self, tool: Tool) -> &[SetKey] { self.tool_sets.get(&library_tool(tool)).map_or(&[], Vec::as_slice) }
    pub fn sets_of_family(&self, family: BrushSetFamily) -> &[SetKey] { self.family_sets.get(&family).map_or(&[], Vec::as_slice) }
    pub fn tools_of_set(&self, set: SetKey) -> &[Tool] { self.set_tools.get(&set).map_or(&[], Vec::as_slice) }
    pub fn primary_tool_of_set(&self, set: SetKey) -> Option<Tool> { self.set_primary_tool.get(&set).copied() }
    pub fn set_has_tool(&self, set: SetKey, tool: Tool) -> bool { self.tools_of_set(set).contains(&library_tool(tool)) }
    pub fn can_erase(&self, id: u32) -> bool { self.eraser_eligible.contains(&id) }
    pub fn set_in_family(&self, set: SetKey, family: BrushSetFamily) -> bool {
        self.sets_of_family(family).contains(&set)
    }
    pub fn can_show_under(&self, set: SetKey) -> bool {
        set.is_own() && (self.brushes_of(set).is_empty() || self.set_in_family(set, BrushSetFamily::Drawing))
    }
    pub fn primary_family_of_set(&self, set: SetKey) -> Option<BrushSetFamily> {
        self.primary_tool_of_set(set).and_then(BrushSetFamily::of_tool)
    }
    pub fn brushes_of(&self, set: SetKey) -> &[u32] { self.set_brushes.get(&set).map_or(&[], Vec::as_slice) }
    pub fn brushes_of_in_family(&self, set: SetKey, family: Option<BrushSetFamily>) -> Vec<u32> {
        let members = self.brushes_of(set);
        if family == Some(BrushSetFamily::Eraser) {
            members.iter().copied().filter(|id| self.can_erase(*id)).collect()
        } else {
            members.to_vec()
        }
    }
    pub fn brush_count_in_family(&self, set: SetKey, family: Option<BrushSetFamily>) -> usize {
        let members = self.brushes_of(set);
        if family == Some(BrushSetFamily::Eraser) {
            members.iter().filter(|id| self.can_erase(**id)).count()
        } else {
            members.len()
        }
    }
    pub fn set_of(&self, brush_id: u32) -> Option<SetKey> { self.brush_set.get(&brush_id).copied() }
    pub fn first_brush_in_set(&self, set: SetKey) -> Option<u32> { self.brushes_of(set).first().copied() }
    pub fn first_set_of(&self, tool: Tool) -> Option<SetKey> {
        let sets = self.sets_of(tool);
        sets.iter().copied().find(|&s| self.first_brush_in_set(s).is_some()).or_else(|| sets.first().copied())
    }
    pub fn first_set_of_family(&self, family: BrushSetFamily) -> Option<SetKey> {
        let sets = self.sets_of_family(family);
        sets.iter().copied().find(|&s| self.brush_count_in_family(s, Some(family)) > 0).or_else(|| sets.first().copied())
    }
    pub fn brush_family_for(&self, set: SetKey, base_tool: Tool) -> Option<BrushSetFamily> {
        if base_tool == Tool::Eraser {
            return None;
        }
        if let Some(family) = BrushSetFamily::of_tool(base_tool) && self.set_in_family(set, family) {
            return Some(family);
        }
        self.primary_family_of_set(set)
    }
    pub fn brush_family(&self, memory: &ToolMemory, id: u32) -> Option<BrushSetFamily> {
        let set = memory.effective_set(self, id)?;
        let base_tool = memory.operation_tool(id).ok()?;
        self.brush_family_for(set, base_tool)
    }
    pub fn brush_memory_tool_for(&self, set: SetKey, base_tool: Tool) -> Option<Tool> {
        if self.set_has_tool(set, base_tool) {
            return Some(base_tool);
        }
        let family = BrushSetFamily::of_tool(base_tool)?;
        self.tools_of_set(set).iter().copied().find(|&tool| BrushSetFamily::of_tool(tool) == Some(family))
            .or_else(|| self.primary_tool_of_set(set))
    }
    pub fn brush_memory_tool(&self, memory: &ToolMemory, id: u32) -> Option<Tool> {
        let set = memory.effective_set(self, id)?;
        let base_tool = memory.operation_tool(id).ok()?;
        self.brush_memory_tool_for(set, base_tool)
    }
    pub(crate) fn button_icon(&self, memory: &ToolMemory, id: u32) -> &'static str {
        match (self.brush_memory_tool(memory, id), memory.tool_of(id)) {
            (Some(shown), Some(own)) if shown != own => library_tool_icon(shown),
            _ => tools::icon(memory.base_id(id)),
        }
    }
    pub fn recent_brushes(&self, memory: &ToolMemory) -> Vec<(u32, bool)> {
        self.recent_brushes_in(memory, None)
    }
    pub fn recent_brushes_in(&self, memory: &ToolMemory, family: Option<BrushSetFamily>) -> Vec<(u32, bool)> {
        let erasing = family == Some(BrushSetFamily::Eraser);
        let fallback_native = erasing && memory.eraser_recent.is_empty();
        let accepts = |id: u32, pinned: bool| {
            let known = if pinned { memory.effective_set(self, id).is_some() } else { self.brush_set.contains_key(&id) };
            known && if erasing {
                memory.can_erase(id) && (pinned || !fallback_native || memory.is_native_eraser(id))
            } else {
                family.is_none_or(|f| self.brush_family(memory, id) == Some(f))
            }
        };
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        for &id in &memory.pins {
            if accepts(id, true) && seen.insert(id) { out.push((id, true)); }
        }
        let mut unpinned = 0usize;
        for &id in memory.recents(family) {
            if unpinned >= MAX_RECENT_BRUSHES { break; }
            if accepts(id, false) && seen.insert(id) {
                out.push((id, false));
                unpinned += 1;
            }
        }
        out
    }
    pub(crate) fn movable_sets_for(
        &self,
        set: SetKey,
        family: Option<BrushSetFamily>,
        tool: Option<Tool>,
    ) -> Result<Option<Vec<SetKey>>, String> {
        if !self.has_set(set) { return Err("Unknown brush set".into()); }
        let library = self.library_of(set);
        if family == Some(BrushSetFamily::Eraser) {
            if set == ERASER_HOME { return Ok(None); }
            let mut shared = self.in_library(self.sets_of_family(BrushSetFamily::Eraser), library);
            shared.retain(|&shown| shown != ERASER_HOME);
            return shared.contains(&set).then_some(Some(shared)).ok_or_else(|| "Unknown brush set".into());
        }
        let list = if let Some(f) = family.filter(|&f| self.set_in_family(set, f)) {
            self.sets_of_family(f)
        } else if let Some(t) = tool.map(library_tool).filter(|&t| self.set_has_tool(set, t)) {
            self.sets_of(t)
        } else if let Some(f) = self.primary_family_of_set(set) {
            self.sets_of_family(f)
        } else {
            let t = self.primary_tool_of_set(set).ok_or("Unknown brush set")?;
            self.sets_of(t)
        };
        Ok(Some(self.in_library(list, library)))
    }
    pub(crate) fn translate_drop(&self, destination: SetKey, index: Option<usize>, family: Option<BrushSetFamily>) -> Option<usize> {
        let vis_gap = index?;
        if family != Some(BrushSetFamily::Eraser) { return Some(vis_gap); }
        let vis = self.brushes_of_in_family(destination, family);
        let full = self.brushes_of(destination);
        Some(if vis_gap == 0 {
            vis.first().and_then(|id| full.iter().position(|x| x == id)).unwrap_or(0)
        } else if let Some(neighbor) = vis.get(vis_gap) {
            full.iter().position(|x| x == neighbor).unwrap_or(full.len())
        } else {
            vis.last().and_then(|id| full.iter().position(|x| x == id).map(|p| p + 1)).unwrap_or(full.len())
        })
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
            SetKey::Own(id) => memory.sets.get(&id).and_then(|own| own.origin).map_or_else(|| self.automatic_set_icon(memory, set), ToolGroup::icon),
        }
    }
    pub(crate) fn automatic_set_icon(&self, memory: &ToolMemory, set: SetKey) -> &'static str {
        let made_for = || if let SetKey::Own(id) = set { memory.sets.get(&id).map(|own| own.tool) } else { None };
        self.primary_tool_of_set(set).or_else(made_for).map_or("paint", library_tool_icon)
    }
    pub fn brushes_to_send(&self, ids: &[u32], destination: SetKey) -> Result<Vec<u32>, String> {
        if !self.has_set(destination) { return Err("Unknown brush set".into()); }
        let mut seen = HashSet::new();
        Ok(ids.iter().copied().filter(|&id| self.brush_set.contains_key(&id) && seen.insert(id)).collect())
    }
    pub fn brush_name_check(&self, memory: &ToolMemory, exclude_id: Option<u32>, set: SetKey, l: &Localizer) -> crate::BrushNameCheck {
        let taken = self.brushes_of(set).iter().copied()
            .filter(|&o| Some(o) != exclude_id)
            .filter_map(|o| memory.label(o, l)).map(|s| s.to_lowercase()).collect();
        name_check(taken, Arc::from(format_group_msg(l, MessageId::BRUSH_SETTINGS_NAME_TAKEN, &self.set_label(memory, set, l))), l)
    }
    pub fn set_name_check(&self, memory: &ToolMemory, library: LibraryKey, exclude_set: Option<SetKey>, l: &Localizer) -> crate::BrushNameCheck {
        let taken = self.sets_of_library(library).iter().copied()
            .filter(|&o| Some(o) != exclude_set)
            .map(|o| self.set_label(memory, o, l).to_lowercase()).collect();
        name_check(taken, l.text(MessageId::BRUSH_LIBRARY_SET_NAME_TAKEN), l)
    }
}

fn format_group_msg(l: &Localizer, id: MessageId, group: &str) -> String {
    let mut args = fluent_bundle::FluentArgs::new();
    args.set("group", group);
    l.format(id, &args)
}

pub(super) fn numbered_names<K: Copy>(rows: Vec<(K, Arc<str>, bool)>, arrives: impl Fn(&K) -> bool) -> Vec<(K, String)> {
    let word = |name: &str| name.trim().to_lowercase();
    let (new, there): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(row, _, own)| *own && arrives(row));
    let app: HashSet<String> = there.iter().filter(|(row, ..)| arrives(row)).map(|(_, name, _)| word(name)).collect();
    let mut taken: HashSet<String> = there.iter().map(|(_, name, _)| word(name)).collect();
    there.into_iter().filter(|(_, name, own)| *own && app.contains(&word(name))).chain(new).map(|(row, name, _)| {
        let name = crate::brush_pack::unique_name_in_taken(&name, &taken);
        taken.insert(word(&name));
        (row, name)
    }).collect()
}

pub(super) fn equal_names<T: Copy + Ord>(items: &[T], touched: &BTreeSet<T>, label: impl Fn(T) -> Arc<str>) -> impl Iterator<Item = String> {
    let mut names: HashMap<String, (usize, bool)> = HashMap::new();
    for &item in items {
        let (count, changed) = names.entry(label(item).trim().to_lowercase()).or_default();
        (*count, *changed) = (*count + 1, *changed || touched.contains(&item));
    }
    names.into_iter().filter_map(|(name, (count, changed))| (changed && count > 1).then_some(name))
}

fn name_check(taken: Vec<String>, taken_message: Arc<str>, l: &Localizer) -> crate::BrushNameCheck {
    crate::BrushNameCheck {
        limit: SET_NAME_LIMIT,
        taken,
        missing: l.text(MessageId::BRUSH_SETTINGS_NAME_MISSING),
        too_long: l.text(MessageId::BRUSH_SETTINGS_NAME_LONG),
        taken_message,
    }
}
