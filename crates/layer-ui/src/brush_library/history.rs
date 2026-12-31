use super::ops::apply_patch_with_slots;
use super::resolved::equal_names;
use super::{BrushLibraryOp, LibraryKey, OwnLibrary, OwnSet, ResolvedLibrary, SetKey, SlotDelta, MAX_RECENT_BRUSHES};
use crate::brush_settings::BrushValues;
use crate::localization::Localizer;
use crate::toolbar_preview::SliderBookmarks;
use crate::tools::{self, OwnBrush, Tool, ToolGroup, ToolMemory};
use crate::{SetListKey, UiAction};
use layer_core::authored::PortableId;
use layer_core::recipe::{RecipeChange, SavedRecipe};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

const MAX_HISTORY_STEPS: usize = 200;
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

fn check_map<K: Ord, V: PartialEq>(current: &BTreeMap<K, V>, delta: &MapDelta<K, V>, redo: bool) -> bool {
    delta.iter().all(|(k, (b, a))| current.get(k) == (if redo { b } else { a }).as_ref())
}

fn apply_map<K: Ord + Clone, V: Clone + PartialEq>(current: &mut BTreeMap<K, V>, delta: &MapDelta<K, V>, redo: bool) {
    for (k, (b, a)) in delta {
        let (expected, target) = if redo { (b, a) } else { (a, b) };
        if current.get(k) != expected.as_ref() { continue; }
        match target {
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

fn apply_nested_map<K: Ord + Clone, V: Clone + PartialEq>(outer: &mut BTreeMap<u32, BTreeMap<K, V>>, id: u32, delta: &MapDelta<K, V>, redo: bool) {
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
    pub second_texture: Option<(Option<crate::SavedBrushTexture>, Option<crate::SavedBrushTexture>)>,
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
            second_texture: diff_opt_field(&before.second_texture, &after.second_texture),
            brush_type: diff_opt_field(&before.brush_type, &after.brush_type),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.settings.is_empty() && self.colors.is_empty() && self.curves.is_empty()
            && self.tip.is_none() && self.second_tip.is_none() && self.texture.is_none() && self.second_texture.is_none()
            && self.brush_type.is_none()
    }

    fn merge(&mut self, next: Self) {
        merge_map_delta(&mut self.settings, next.settings);
        merge_map_delta(&mut self.colors, next.colors);
        merge_map_delta(&mut self.curves, next.curves);
        merge_opt_delta(&mut self.tip, next.tip);
        merge_opt_delta(&mut self.second_tip, next.second_tip);
        merge_opt_delta(&mut self.texture, next.texture);
        merge_opt_delta(&mut self.second_texture, next.second_texture);
        merge_opt_delta(&mut self.brush_type, next.brush_type);
    }

    #[allow(clippy::too_many_arguments)]
    fn check(
        &self,
        settings: Option<&BTreeMap<String, f32>>,
        colors: Option<&BTreeMap<String, layer_core::color::RgbColor>>,
        curves: Option<&crate::CurveOverrides>,
        images: crate::SavedBrushImages,
        brush_type: Option<crate::BrushType>,
        redo: bool,
        skip_working: bool,
    ) -> bool {
        let settings_ok = self.settings.iter().all(|(k, (b, a))| {
            (skip_working && crate::tool_settings::is_working_setting(k))
                || settings.and_then(|m| m.get(k)) == (if redo { b } else { a }).as_ref()
        });
        settings_ok
            && check_nested_map(colors, &self.colors, redo)
            && check_nested_map(curves, &self.curves, redo)
            && self.tip.as_ref().is_none_or(|(b, a)| images.tip == (if redo { b } else { a }).as_ref())
            && self.second_tip.as_ref().is_none_or(|(b, a)| images.second_tip == (if redo { b } else { a }).as_ref())
            && self.texture.as_ref().is_none_or(|(b, a)| images.texture == (if redo { b } else { a }).as_ref())
            && self.second_texture.as_ref().is_none_or(|(b, a)| images.second_texture == (if redo { b } else { a }).as_ref())
            && self.brush_type.as_ref().is_none_or(|(b, a)| brush_type == *(if redo { b } else { a }))
    }

    fn apply_overrides(&self, current: &mut ToolMemory, preset: u32, redo: bool) {
        apply_nested_map(&mut current.overrides, preset, &self.settings, redo);
        apply_nested_map(&mut current.colors, preset, &self.colors, redo);
        apply_nested_map(&mut current.curves, preset, &self.curves, redo);
        apply_opt_map(&mut current.tips, preset, &self.tip, redo);
        apply_opt_map(&mut current.second_tips, preset, &self.second_tip, redo);
        apply_opt_map(&mut current.textures, preset, &self.texture, redo);
        apply_opt_map(&mut current.second_textures, preset, &self.second_texture, redo);
        apply_opt_map(&mut current.brush_types, preset, &self.brush_type, redo);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct BrushValuesDelta {
    #[serde(default, skip_serializing_if = "BrushFieldChanges::is_empty")]
    pub overrides: BrushFieldChanges,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub eraser_values: MapDelta<String, f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    baseline: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "RecipeChange::is_empty")]
    pub recipe: RecipeChange,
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
        let eraser_values = if include_working {
            diff_map(&before.eraser_values, &after.eraser_values)
        } else {
            BTreeMap::new()
        };
        let recipes = before.recipe.as_ref().zip(after.recipe.as_ref()).filter(|(before, after)| before != after);
        let recipe = recipes.and_then(|(before, after)| Some(RecipeChange::between(&before.read("")?, &after.read("")?))).unwrap_or_default();
        let mut delta = Self { overrides, eraser_values, baseline: None, recipe, generation: None };
        if !delta.is_empty() && let (Some(bg), Some(ag)) = (before.generation, after.generation) && bg != ag {
            delta.generation = Some((bg, ag));
        }
        delta
    }

    pub fn is_empty(&self) -> bool { self.overrides.is_empty() && self.eraser_values.is_empty() && self.recipe.is_empty() }

    pub fn single_coalesce_key(&self) -> Option<String> {
        if !self.recipe.is_empty() || !self.eraser_values.is_empty() || !self.overrides.colors.is_empty()
            || self.overrides.tip.is_some() || self.overrides.second_tip.is_some() || self.overrides.texture.is_some() || self.overrides.second_texture.is_some() || self.overrides.brush_type.is_some()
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
        merge_map_delta(&mut self.eraser_values, next.eraser_values);
        if let Some((nb, na)) = next.generation {
            self.generation = Some(match self.generation {
                Some((ob, _)) => (ob, na),
                None => (nb, na),
            });
        }
    }

    fn can_apply_fields(&self, current: &ToolMemory, preset: u32, redo: bool, require_exists: bool, skip_working: bool) -> bool {
        if require_exists && !current.exists(preset) { return false; }
        if !self.overrides.check(
            current.overrides.get(&preset),
            current.colors.get(&preset),
            current.curves.get(&preset),
            current.images(preset),
            current.brush_types.get(&preset).copied(),
            redo,
            skip_working,
        ) {
            return false;
        }
        if !skip_working && !check_nested_map(current.eraser_values.get(&preset), &self.eraser_values, redo) {
            return false;
        }
        self.baseline.is_none() && (self.recipe.is_empty() || self.changed_recipe(current, preset, redo).is_some())
    }

    fn changed_recipe(&self, current: &ToolMemory, preset: u32, redo: bool) -> Option<SavedRecipe> {
        let recipe = current.look(preset)?.saved.read("")?;
        let changed = if redo { self.recipe.apply(&recipe) } else { self.recipe.clone().inverted().apply(&recipe) };
        (&changed?).try_into().ok()
    }

    pub fn can_apply(&self, current: &ToolMemory, preset: u32, redo: bool) -> bool {
        self.can_apply_fields(current, preset, redo, true, false)
    }

    pub fn apply(&self, current: &mut ToolMemory, preset: u32, redo: bool) {
        if !current.exists(preset) { current.clear_brush_overrides(preset); return; }
        self.overrides.apply_overrides(current, preset, redo);
        apply_nested_map(&mut current.eraser_values, preset, &self.eraser_values, redo);
        let recipe = (!self.recipe.is_empty()).then(|| self.changed_recipe(current, preset, redo)).flatten();
        if let Some(own) = current.brushes.get_mut(&preset) {
            if let Some(recipe) = recipe { own.put(recipe); }
            if let Some((bg, ag)) = self.generation { step_generation(&mut own.generation, bg, ag, redo); }
        }
        current.refresh_compiled_curves(preset);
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

fn check_order_deltas<'a, C: Copy + Eq + Ord, T: Copy + Eq + std::hash::Hash + 'a>(
    deltas: &[OrderDelta<C, T>],
    redo: bool,
    list_of: impl Fn(C) -> &'a [T],
    item_live: impl Fn(T) -> bool,
    container_live: impl Fn(C) -> bool,
) -> bool {
    let mut lists: BTreeMap<C, (&'a [T], HashMap<T, usize>)> = BTreeMap::new();
    for container in deltas.iter().flat_map(|delta| [delta.before, delta.after]).flatten().map(|slot| slot.container) {
        lists.entry(container).or_insert_with(|| {
            let list = list_of(container);
            (list, list.iter().enumerate().map(|(at, &item)| (item, at)).collect())
        });
    }
    for delta in deltas {
        let (expected, target) = if redo { (delta.before, delta.after) } else { (delta.after, delta.before) };
        if let Some(exp) = expected {
            let (list, places) = &lists[&exp.container];
            let Some(&pos) = places.get(&delta.item) else { return false };
            if target.is_some_and(|t| t.container == exp.container) {
                if let Some(next) = exp.next && places.contains_key(&next) {
                    if list.get(pos + 1) != Some(&next) { return false; }
                } else if let Some(prev) = exp.prev && places.contains_key(&prev)
                    && (pos == 0 || list.get(pos - 1) != Some(&prev))
                {
                    return false;
                }
            }
        } else if let Some(tgt) = target && lists[&tgt.container].1.contains_key(&delta.item) {
            return false;
        }
        if let Some(tgt) = target && (!item_live(delta.item) || !container_live(tgt.container)) {
            return false;
        }
    }
    true
}

type Arrivals<C, T> = Vec<(OrderSlot<C, T>, T)>;

fn apply_order_deltas<C: Copy + Ord, T: Copy + Eq + std::hash::Hash>(
    lists: &mut BTreeMap<C, Vec<T>>,
    deltas: &[OrderDelta<C, T>],
    redo: bool,
) {
    let moved: HashSet<T> = deltas.iter().map(|delta| delta.item).collect();
    let mut arriving: BTreeMap<C, Arrivals<C, T>> = BTreeMap::new();
    for delta in deltas {
        if let Some(slot) = if redo { delta.after } else { delta.before } {
            arriving.entry(slot.container).or_default().push((slot, delta.item));
        }
    }
    for (container, list) in lists.iter_mut() {
        list.retain(|item| !moved.contains(item));
        let Some(mut arriving) = arriving.remove(container) else { continue };
        arriving.sort_by_key(|(slot, _)| slot.index);
        let places: HashMap<T, usize> = list.iter().enumerate().map(|(at, &item)| (item, at)).collect();
        let mut runs: Vec<(usize, Vec<T>)> = arriving.chunk_by(|(a, _), (b, _)| b.index == a.index + 1).map(|run| {
            let (prev, next) = (run[0].0.prev, run[run.len() - 1].0.next);
            let at = next.and_then(|item| places.get(&item).copied())
                .or_else(|| prev.and_then(|item| places.get(&item)).map(|at| at + 1))
                .unwrap_or_else(|| if prev.is_none() && next.is_some() { 0 } else { list.len() });
            (at, run.iter().map(|&(_, item)| item).collect())
        }).collect();
        runs.sort_by_key(|&(at, _)| at);
        let mut placed = Vec::with_capacity(list.len() + arriving.len());
        let mut from = 0;
        for (at, run) in runs {
            placed.extend_from_slice(&list[from..at]);
            placed.extend(run);
            from = at;
        }
        placed.extend_from_slice(&list[from..]);
        *list = placed;
    }
}

fn step_list(list: &mut Vec<u32>, deltas: &[OrderDelta<(), u32>], redo: bool) {
    if deltas.is_empty() { return; }
    let mut lists = BTreeMap::from([((), std::mem::take(list))]);
    apply_order_deltas(&mut lists, deltas, redo);
    *list = lists.remove(&()).unwrap_or_default();
}

pub(crate) fn same_own_brush(id: u32, a: &OwnBrush, b: &OwnBrush) -> bool {
    a.base == b.base && a.name == b.name && a.meta == b.meta && a.generation == b.generation && same_recipe(id, a, b)
}

fn same_recipe(id: u32, a: &OwnBrush, b: &OwnBrush) -> bool {
    let same_fields = || a.settings == b.settings && a.colors == b.colors && a.curves == b.curves && a.tip == b.tip && a.second_tip == b.second_tip
        && a.texture == b.texture && a.brush_type == b.brush_type && a.options == b.options;
    a.recipe == b.recipe && (a.recipe.is_some() || same_fields()) || a.look(id).saved == b.look(id).saved
}

fn same_own_set(a: &OwnSet, b: &OwnSet) -> bool {
    a.id == b.id && a.tool == b.tool && a.show_under == b.show_under && a.name == b.name && a.origin == b.origin && a.generation == b.generation
}

fn restore_remembered_opt(current: &mut Option<u32>, delta: Option<(Option<u32>, Option<u32>)>, redo: bool) {
    if let Some((b, a)) = delta {
        let (expected, target) = if redo { (b, a) } else { (a, b) };
        if *current == expected { *current = target; }
    }
}

macro_rules! for_strict_maps {
    ($m:ident) => {
        $m!(members, panel, libraries, set_libraries)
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
    pub set_show_under: MapDelta<u32, Tool>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub set_origins: MapDelta<u32, ToolGroup>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub set_tools: BTreeMap<u32, (Tool, Tool)>,
    #[serde(default, with = "u32_map", skip_serializing_if = "BTreeMap::is_empty")]
    pub set_generations: BTreeMap<u32, (u64, u64)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub set_order_positions: Vec<OrderDelta<(), SetKey>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_order: Option<(Vec<SetKey>, Vec<SetKey>)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub brush_positions: Vec<OrderDelta<SetKey, u32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub members: MapDelta<SetKey, Vec<u32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pins: Vec<OrderDelta<(), u32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<OrderDelta<(), u32>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub eraser_recent: Vec<OrderDelta<(), u32>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub libraries: MapDelta<PortableId, OwnLibrary>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub set_libraries: MapDelta<SetKey, PortableId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_positions: Vec<OrderDelta<(), LibraryKey>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_library_name: Option<(Option<String>, Option<String>)>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remembered_eraser: Option<(Option<u32>, Option<u32>)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    equal_names: BTreeSet<String>,
}

fn diff_list<T: Copy + Eq + Ord>(touched: &[T], before: &[T], after: &[T]) -> Vec<OrderDelta<(), T>> {
    diff_order_touched(touched, |_| Some(()), |_| Some(()), |()| before, |()| after)
}

#[derive(Default)]
pub(super) struct TouchedOrder {
    pub(super) libraries: Vec<LibraryKey>,
    pub(super) sets: Vec<SetKey>,
    pub(super) brushes: Vec<u32>,
    pub(super) pins: Vec<u32>,
    pub(super) restored: bool,
}

fn brush_values_differ(before: &ToolMemory, after: &ToolMemory, id: u32) -> bool {
    before.overrides.get(&id) != after.overrides.get(&id)
        || before.eraser_values.get(&id) != after.eraser_values.get(&id)
        || before.colors.get(&id) != after.colors.get(&id)
        || before.curves.get(&id) != after.curves.get(&id)
        || before.tips.get(&id) != after.tips.get(&id)
        || before.second_tips.get(&id) != after.second_tips.get(&id)
        || before.textures.get(&id) != after.textures.get(&id)
        || before.second_textures.get(&id) != after.second_textures.get(&id)
        || before.brush_types.get(&id) != after.brush_types.get(&id)
        || before.brushes.get(&id).zip(after.brushes.get(&id)).is_some_and(|(before, after)| !same_recipe(id, before, after))
}

fn strip_set_uid(mut set: OwnSet) -> OwnSet {
    set.uid = None;
    set
}

impl BrushHistoryPatch {
    pub(super) fn diff_for_op(before: &ToolMemory, after: &ToolMemory, touched: &TouchedOrder) -> Self {
        let mut brushes = BTreeMap::new();
        let mut deletion_epochs = BTreeMap::new();
        let mut brush_names = BTreeMap::new();
        for &id in before.brushes.keys().chain(after.brushes.keys()) {
            match (before.brushes.get(&id), after.brushes.get(&id)) {
                (Some(b), None) => {
                    brushes.entry(id).or_insert((Some(b.clone()), None));
                    if let Some(&epoch) = after.deletion_epochs.get(&id) {
                        deletion_epochs.insert(id, epoch);
                    }
                }
                (None, Some(a)) => { brushes.entry(id).or_insert((None, Some(a.clone()))); }
                (Some(b), Some(a)) if b.base != a.base || b.meta != a.meta => {
                    brushes.entry(id).or_insert((Some(b.clone()), Some(a.clone())));
                }
                (Some(b), Some(a)) if b.name != a.name => {
                    brush_names.entry(id).or_insert((b.name.clone(), a.name.clone(), b.generation, a.generation));
                }
                _ => {}
            }
        }
        let mut sets = BTreeMap::new();
        let mut set_names = BTreeMap::new();
        let mut set_show_under = BTreeMap::new();
        let mut set_origins = BTreeMap::new();
        let mut set_tools = BTreeMap::new();
        let mut set_generations = BTreeMap::new();
        for &id in before.sets.keys().chain(after.sets.keys()) {
            match (before.sets.get(&id), after.sets.get(&id)) {
                (Some(b), None) => { sets.entry(id).or_insert((Some(strip_set_uid(b.clone())), None)); }
                (None, Some(a)) => { sets.entry(id).or_insert((None, Some(strip_set_uid(a.clone())))); }
                (Some(b), Some(a)) => {
                    if b.name != a.name { set_names.entry(id).or_insert((b.name.clone(), a.name.clone())); }
                    if b.show_under != a.show_under { set_show_under.insert(id, (b.show_under, a.show_under)); }
                    if b.origin != a.origin { set_origins.insert(id, (b.origin, a.origin)); }
                    if b.tool != a.tool { set_tools.insert(id, (b.tool, a.tool)); }
                    if b.generation != a.generation { set_generations.entry(id).or_insert((b.generation, a.generation)); }
                }
                _ => {}
            }
        }
        let mut set_libraries = diff_map(&before.set_libraries, &after.set_libraries);
        for &id in sets.keys() { set_libraries.entry(SetKey::Own(id)).or_insert((None, None)); }
        let mut values = BTreeMap::new();
        let mut seen_values = BTreeSet::new();
        for &id in before.brushes.keys().chain(after.brushes.keys())
            .chain(before.overrides.keys()).chain(after.overrides.keys())
            .chain(before.eraser_values.keys()).chain(after.eraser_values.keys())
            .chain(before.colors.keys()).chain(after.colors.keys())
            .chain(before.curves.keys()).chain(after.curves.keys())
            .chain(before.tips.keys()).chain(after.tips.keys())
            .chain(before.second_tips.keys()).chain(after.second_tips.keys())
            .chain(before.textures.keys()).chain(after.textures.keys())
            .chain(before.second_textures.keys()).chain(after.second_textures.keys())
            .chain(before.brush_types.keys()).chain(after.brush_types.keys())
        {
            let include_working = touched.restored || before.exists(id) != after.exists(id);
            if seen_values.insert(id) && brush_values_differ(before, after, id) {
                let delta = BrushValuesDelta::diff_with_options(&before.values(id), &after.values(id), None, include_working);
                if !delta.is_empty() { values.insert(id, delta); }
            }
        }
        let (set_order_positions, set_order, brush_positions, members) = if touched.restored {
            (
                Vec::new(),
                (before.set_order != after.set_order).then(|| (before.set_order.clone(), after.set_order.clone())),
                Vec::new(),
                diff_map(&before.members, &after.members),
            )
        } else if touched.sets.is_empty() && touched.brushes.is_empty() {
            (Vec::new(), None, Vec::new(), BTreeMap::new())
        } else {
            let before_res = ResolvedLibrary::of(before);
            let after_res = ResolvedLibrary::of(after);
            let set_order_positions = diff_list(&touched.sets, before_res.all_sets(), after_res.all_sets());
            let brush_positions = diff_order_touched(
                &touched.brushes,
                |id| before_res.set_of(id),
                |id| after_res.set_of(id),
                |s| before_res.brushes_of(s),
                |s| after_res.brushes_of(s),
            );
            (set_order_positions, None, brush_positions, BTreeMap::new())
        };
        Self {
            brushes,
            deletion_epochs,
            brush_names,
            sets,
            set_names,
            set_show_under,
            set_origins,
            set_tools,
            set_generations,
            set_order_positions,
            set_order,
            brush_positions,
            members,
            pins: diff_list(&touched.pins, &before.pins, &after.pins),
            recent: diff_list(&touched.pins, &before.recent, &after.recent),
            eraser_recent: diff_list(&touched.pins, &before.eraser_recent, &after.eraser_recent),
            libraries: diff_map(&before.libraries, &after.libraries),
            set_libraries,
            library_positions: diff_list(&touched.libraries, &before.ordered_libraries(), &after.ordered_libraries()),
            main_library_name: diff_opt_field(&before.main_library_name, &after.main_library_name),
            values,
            panel: diff_map(&before.panel, &after.panel),
            remembered_tools: diff_map(&before.tools, &after.tools),
            remembered_groups: diff_map(&before.groups, &after.groups),
            remembered_sets: diff_map(&before.remembered_sets, &after.remembered_sets),
            remembered_drawing: (before.drawing != after.drawing).then_some((before.drawing, after.drawing)),
            remembered_sculpt: (before.sculpt != after.sculpt).then_some((before.sculpt, after.sculpt)),
            remembered_eraser: (before.eraser != after.eraser).then_some((before.eraser, after.eraser)),
            equal_names: BTreeSet::new(),
        }
    }

    pub(crate) fn arrivals(&self, redo: bool) -> BTreeSet<SetListKey> {
        fn come<K: Copy, V>(changes: &MapDelta<K, V>, redo: bool) -> impl Iterator<Item = K> + '_ {
            changes.iter().filter(move |(_, (before, after))| if redo { before.is_none() && after.is_some() } else { before.is_some() && after.is_none() }).map(|(&key, _)| key)
        }
        come(&self.libraries, redo).map(|id| SetListKey::Library(LibraryKey::Own(id)))
            .chain(come(&self.sets, redo).map(|id| SetListKey::Set(SetKey::Own(id))))
            .chain(come(&self.brushes, redo).map(SetListKey::Brush)).collect()
    }

    pub(crate) fn touched_brushes(&self) -> impl Iterator<Item = u32> + '_ {
        self.brushes.keys().chain(self.brush_names.keys()).chain(self.values.keys()).copied()
    }

    pub fn can_apply(&self, current: &ToolMemory, redo: bool, l: &Localizer) -> bool {
        macro_rules! check_all { ($($f:ident),+) => { $(check_map(&current.$f, &self.$f, redo))&&+ }; }
        if !for_strict_maps!(check_all) { return false; }
        if let Some((b, a)) = &self.set_order && &current.set_order != if redo { b } else { a } {
            return false;
        }
        for (&id, (b, a)) in &self.brushes {
            let (expected, target) = if redo { (b, a) } else { (a, b) };
            let matches = match (current.brushes.get(&id), expected) {
                (Some(cur), Some(exp)) => same_own_brush(id, cur, exp) && (redo || b.is_some() || !current.has_changes(id)),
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
        let set_live = |set: SetKey| match set {
            SetKey::Builtin(_) => true,
            SetKey::Own(id) => self.sets.get(&id).map_or_else(|| current.sets.contains_key(&id), |(b, a)| (if redo { a } else { b }).is_some()),
        };
        let library_live = |id: PortableId| self.libraries.get(&id).map_or_else(|| current.libraries.contains_key(&id), |(b, a)| (if redo { a } else { b }).is_some());
        let brush_live = |id: u32| self.brushes.get(&id).map_or_else(|| current.exists(id), |(b, a)| (if redo { a } else { b }).is_some());
        let resolved = ResolvedLibrary::of(current);
        for (&id, (b, a)) in &self.sets {
            let (expected, target) = if redo { (b, a) } else { (a, b) };
            let matches = match (current.sets.get(&id), expected) {
                (Some(cur), Some(exp)) => {
                    let leaves_set = |bid: u32| self.brush_positions.iter().any(|d| {
                        d.item == bid && d.after.is_some_and(|s| s.container == SetKey::Own(id)) && d.before.is_some_and(|s| s.container != SetKey::Own(id))
                    });
                    same_own_set(cur, exp)
                        && (target.is_some() || redo || self.members.contains_key(&SetKey::Own(id)) || resolved.brushes_of(SetKey::Own(id)).iter().all(|&bid| !brush_live(bid) || leaves_set(bid)))
                }
                (None, None) => true,
                _ => false,
            };
            if !matches { return false; }
        }
        for (&id, (b, a)) in &self.set_names {
            if current.sets.get(&id).map(|s| &s.name) != Some(if redo { b } else { a }) { return false; }
        }
        for (&id, (b, a)) in &self.set_show_under {
            if current.sets.get(&id).map(|s| &s.show_under) != Some(if redo { b } else { a }) { return false; }
        }
        for (&id, (b, a)) in &self.set_origins {
            if current.sets.get(&id).map(|s| &s.origin) != Some(if redo { b } else { a }) { return false; }
        }
        for (&id, (b, a)) in &self.set_tools {
            if current.sets.get(&id).map(|s| &s.tool) != Some(if redo { b } else { a }) { return false; }
        }
        if let Some((b, a)) = &self.main_library_name && &current.main_library_name != if redo { b } else { a } { return false; }
        if !self.set_libraries.iter().all(|(&set, (b, a))| (if redo { a } else { b }).is_none_or(|library| library_live(library) && set_live(set))) {
            return false;
        }
        if current.set_libraries.iter().any(|(set, library)| {
            current.libraries.contains_key(library) && !library_live(*library) && !self.set_libraries.contains_key(set)
        }) {
            return false;
        }
        if !check_order_deltas(&self.set_order_positions, redo, |()| resolved.all_sets(), set_live, |()| true)
            || !check_order_deltas(&self.library_positions, redo, |()| &resolved.libraries, |library| library.own().is_none_or(library_live), |()| true)
            || !check_order_deltas(&self.brush_positions, redo, |set| resolved.brushes_of(set), brush_live, set_live)
            || !check_order_deltas(&self.pins, redo, |()| &current.pins, brush_live, |()| true)
        {
            return false;
        }
        for (&id, delta) in &self.values {
            let stays = !self.brushes.contains_key(&id) || current.brushes.contains_key(&id);
            if !delta.can_apply_fields(current, id, redo, stays, stays) { return false; }
        }
        if !self.members.iter().all(|(&set, (b, a))| {
            let Some(list) = (if redo { a } else { b }) else { return true };
            set_live(set) && list.iter().all(|&id| brush_live(id))
        }) {
            return false;
        }
        if !self.changes_names_or_places() { return true; }
        let mut sim = current.clone();
        self.apply(&mut sim, redo);
        self.equal_names_in(&sim, redo, l).is_some_and(|names| names.is_subset(&self.equal_names))
    }

    fn changes_names_or_places(&self) -> bool {
        let set_changed = !self.sets.is_empty() || !self.set_names.is_empty() || !self.set_libraries.is_empty();
        let library_changed = !self.libraries.is_empty() || self.main_library_name.is_some();
        let brush_changed = !self.brushes.is_empty() || !self.brush_names.is_empty() || !self.members.is_empty()
            || self.brush_positions.iter().any(|d| d.before.map(|s| s.container) != d.after.map(|s| s.container));
        set_changed || library_changed || brush_changed
    }

    pub(super) fn allow_equal_names(&mut self, before: &ToolMemory, after: &ToolMemory, l: &Localizer) {
        if !self.changes_names_or_places() { return; }
        self.equal_names = [(before, false), (after, true)].into_iter().filter_map(|(tools, redo)| self.equal_names_in(tools, redo, l)).flatten().collect();
    }

    fn equal_names_in(&self, tools: &ToolMemory, redo: bool, l: &Localizer) -> Option<BTreeSet<String>> {
        let resolved = ResolvedLibrary::of(tools);
        let libraries = self.libraries.keys().map(|&id| LibraryKey::Own(id)).chain(self.main_library_name.iter().map(|_| LibraryKey::Main)).collect();
        let mut names: BTreeSet<String> = equal_names(&resolved.libraries, &libraries, |library| resolved.library_label(tools, library, l)).collect();
        let sets: BTreeSet<SetKey> = self.sets.keys().chain(self.set_names.keys()).map(|&id| SetKey::Own(id)).chain(self.set_libraries.keys().copied()).collect();
        let libraries: BTreeSet<LibraryKey> = sets.iter().filter(|&&set| resolved.has_set(set)).map(|&set| resolved.library_of(set)).collect();
        for library in libraries { names.extend(equal_names(resolved.sets_of_library(library), &sets, |set| resolved.set_label(tools, set, l))); }
        if self.brush_positions.iter().any(|d| (if redo { d.after } else { d.before }).is_some_and(|slot| resolved.set_of(d.item) != Some(slot.container))) {
            return None;
        }
        let brushes: BTreeSet<u32> = self.brushes.keys().copied()
            .chain(self.brush_names.keys().copied())
            .chain(self.brush_positions.iter().map(|d| d.item))
            .chain(self.members.values().filter_map(|(b, a)| (if redo { a } else { b }).as_ref()).flatten().copied())
            .filter(|&id| tools.exists(id)).collect();
        for set in brushes.iter().map(|&id| resolved.set_of(id)).collect::<Option<BTreeSet<_>>>()? {
            names.extend(equal_names(resolved.brushes_of(set), &brushes, |id| tools.label(id, l).unwrap_or_default()));
        }
        Some(names)
    }

    fn only_library_name(&self, library: PortableId) -> Option<&str> {
        let (Some(_), Some(after)) = self.libraries.get(&library)? else { return None };
        (*self == Self { libraries: BTreeMap::from([(library, self.libraries[&library].clone())]), ..Self::default() }).then_some(after.name.as_str())
    }

    fn only_set_name(&self, set: u32) -> Option<&str> {
        let (_, after) = self.set_names.get(&set)?;
        (*self == Self { set_names: BTreeMap::from([(set, self.set_names[&set].clone())]), ..Self::default() }).then_some(after.as_str())
    }

    pub fn apply(&self, current: &mut ToolMemory, redo: bool) -> Vec<(u32, u32)> {
        let mut removed_brushes = Vec::new();
        for (&id, (b, a)) in &self.brushes {
            match if redo { a } else { b } {
                Some(own) => {
                    let uid = current.deleted_brush_uids.remove(&id).filter(|_| own.recipe.is_none());
                    current.brushes.insert(id, OwnBrush { uid: own.uid.or(uid), ..own.clone() });
                    current.deleted.remove(&id);
                    current.deletion_epochs.remove(&id);
                    current.bump_next_brush(id);
                    current.refresh_compiled_curves(id);
                }
                None => {
                    if let Some(removed) = current.brushes.remove(&id) {
                        current.record_tombstone(id, removed.known_base(), Some(removed.portable_id(id)));
                        if redo && let Some(&epoch) = self.deletion_epochs.get(&id) {
                            current.deletion_epochs.insert(id, epoch);
                            current.next_deletion = current.next_deletion.max(epoch);
                        }
                        removed_brushes.push((id, removed.known_base()));
                    }
                    current.clear_brush_overrides(id);
                    current.panel.remove(&id);
                }
            }
        }
        if !removed_brushes.is_empty() {
            let removed: HashSet<u32> = removed_brushes.iter().map(|&(id, _)| id).collect();
            for list in [&mut current.recent, &mut current.eraser_recent, &mut current.pins] { list.retain(|id| !removed.contains(id)); }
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
                    current.set_libraries.remove(&SetKey::Own(id));
                    current.set_order.retain(|&e| e != SetKey::Own(id));
                }
            }
        }
        for (&id, (b, a)) in &self.set_names {
            if let Some(set) = current.sets.get_mut(&id) { set.name = if redo { a.clone() } else { b.clone() }; }
        }
        for (&id, &(b, a)) in &self.set_show_under {
            if let Some(set) = current.sets.get_mut(&id) { set.show_under = if redo { a } else { b }; }
        }
        for (&id, &(b, a)) in &self.set_origins {
            if let Some(set) = current.sets.get_mut(&id) { set.origin = if redo { a } else { b }; }
        }
        for (&id, &(b, a)) in &self.set_tools {
            if let Some(set) = current.sets.get_mut(&id) { set.tool = if redo { a } else { b }; }
        }
        for (&id, &(bg, ag)) in &self.set_generations {
            if let Some(set) = current.sets.get_mut(&id) { step_generation(&mut set.generation, bg, ag, redo); }
        }
        macro_rules! apply_all { ($($f:ident),+) => { $(apply_map(&mut current.$f, &self.$f, redo);)+ }; }
        for_strict_maps!(apply_all);
        for &id in self.sets.keys().filter(|id| current.sets.contains_key(id)) { current.members.entry(SetKey::Own(id)).or_default(); }
        if let Some((b, a)) = &self.main_library_name { current.main_library_name = if redo { a.clone() } else { b.clone() }; }
        if !self.library_positions.is_empty() {
            let mut lists = BTreeMap::from([((), current.ordered_libraries())]);
            apply_order_deltas(&mut lists, &self.library_positions, redo);
            current.write_library_order(lists.remove(&()).unwrap_or_default());
        }
        if let Some((b, a)) = &self.set_order {
            current.set_order = if redo { a.clone() } else { b.clone() };
        }
        if !self.set_order_positions.is_empty() {
            let resolved = ResolvedLibrary::of(current);
            let mut lists = BTreeMap::from([((), resolved.all_sets().to_vec())]);
            apply_order_deltas(&mut lists, &self.set_order_positions, redo);
            current.write_set_order(lists.remove(&()).unwrap_or_default());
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
        step_list(&mut current.pins, &self.pins, redo);
        for (list, deltas) in [(&mut current.recent, &self.recent), (&mut current.eraser_recent, &self.eraser_recent)] {
            step_list(list, deltas, redo);
            list.truncate(MAX_RECENT_BRUSHES);
        }
        for (&id, delta) in &self.values {
            delta.apply(current, id, redo);
        }
        apply_map(&mut current.tools, &self.remembered_tools, redo);
        apply_map(&mut current.groups, &self.remembered_groups, redo);
        apply_map(&mut current.remembered_sets, &self.remembered_sets, redo);
        restore_remembered_opt(&mut current.drawing, self.remembered_drawing, redo);
        restore_remembered_opt(&mut current.sculpt, self.remembered_sculpt, redo);
        restore_remembered_opt(&mut current.eraser, self.remembered_eraser, redo);
        current.reconcile_remembered();
        removed_brushes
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrawingPoint { pub drawing: u64, pub checkpoint: u64, pub next_redo: Option<u64> }

impl DrawingPoint {
    pub fn meets(self, other: Self) -> bool { (self.drawing, self.checkpoint) == (other.drawing, other.checkpoint) }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BrushHistoryEntry {
    pub id: u64,
    pub at: Option<DrawingPoint>,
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
    fn slips_under(&self, later: &[Self], current: &ToolMemory, redo: bool, l: &Localizer) -> bool {
        let BrushHistoryKind::Patch { patch, .. } = &self.kind else { return later.is_empty() };
        let set: Vec<u32> = later.iter().filter_map(|step| if let BrushHistoryKind::Values { preset, .. } = step.kind { Some(preset) } else { None }).collect();
        let removes = |id: &u32| patch.brushes.get(id).is_some_and(|(before, after)| (if redo { after } else { before }).is_none());
        !set.iter().any(removes) && (!patch.touched_brushes().any(|id| set.contains(&id)) || self.can_apply(current, redo, l))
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
    pub named: Option<String>,
    pub arrived: BTreeSet<SetListKey>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum QueuedBrushInput {
    Action(UiAction),
    TipImported { preset: u32, target: crate::TipTarget, asset: String, kind: layer_core::tip_masks::PictureKind, replace_first: bool },
    TextureImported { preset: u32, target: crate::TipTarget, asset: String },
    CommitSpring,
    ResetBrushes,
    RememberToolSlots,
    CancelWorkspaceGesture,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BrushWindowHistory {
    next_id: u64,
    seen: BTreeMap<u32, BrushValues>,
    last_coalesce: Option<BrushCoalesce>,
    unnamed: Option<super::LibraryRename>,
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
    pub fn break_coalescing(&mut self) { (self.last_coalesce, self.unnamed) = (None, None); }
    pub fn latest_step_id(&self) -> Option<u64> { self.undo.last().map(|e| e.id) }
    fn steps(&self, redo: bool) -> &[BrushHistoryEntry] { if redo { &self.redo } else { &self.undo } }
    pub fn can(&self, redo: bool) -> bool { !self.steps(redo).is_empty() }
    pub fn next_label(&self, redo: bool) -> Option<&str> { self.steps(redo).last().map(|step| step.label.as_str()) }
    pub fn label(&self, redo: bool, step: usize) -> &str { &self.steps(redo)[step].label }
    pub fn meets_drawing(&self, redo: bool, drawing: u64) -> bool { self.steps(redo).iter().any(|step| step.at.is_some_and(|at| at.drawing == drawing)) }

    pub fn step_at(&self, redo: bool, now: DrawingPoint, current: &ToolMemory, l: &Localizer) -> Option<usize> {
        let steps = self.steps(redo);
        let index = steps.iter().rposition(|step| step.at.is_some())?;
        let at = steps[index].at?;
        if !at.meets(now) || (redo && at.next_redo != now.next_redo) { return None; }
        Some(if steps[index].slips_under(&steps[index + 1..], current, redo, l) { index } else { steps.len() - 1 })
    }

    fn push_entry(&mut self, entry: BrushHistoryEntry) {
        self.unnamed = None;
        self.undo.push(entry);
        if self.undo.len() > MAX_HISTORY_STEPS { self.undo.remove(0); }
        self.redo.clear();
    }

    pub fn observe(&mut self, preset: u32, current: &BrushValues, tip_image: Option<&str>, label: impl FnOnce(Option<&str>) -> String) -> Option<u64> {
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
        let single = tip_image.map(str::to_owned).or_else(|| delta.single_coalesce_key());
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
            id: step_id, at: None, label: label(single.as_deref()), target_brush: Some(preset), target_set: None,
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
            id, at: None, label, target_brush: Some(preset), target_set: None,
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
        at: DrawingPoint,
    ) -> u64 {
        let id = self.alloc_id();
        self.last_coalesce = None;
        for brush_id in patch.touched_brushes() {
            if current.exists(brush_id) { self.seen.insert(brush_id, current.values(brush_id)); } else { self.seen.remove(&brush_id); }
        }
        if let Some(unnamed) = self.unnamed.take()
            && let Some(BrushHistoryEntry { id, at: made, kind: BrushHistoryKind::Patch { patch: created, .. }, .. }) = self.undo.last_mut()
        {
            match unnamed {
                super::LibraryRename::Library(LibraryKey::Own(library)) => if let Some(name) = patch.only_library_name(library)
                    && let Some((None, Some(own))) = created.libraries.get_mut(&library)
                {
                    (own.name, *made) = (name.to_owned(), Some(at));
                    return *id;
                },
                super::LibraryRename::Set(SetKey::Own(set)) => if let Some(name) = patch.only_set_name(set)
                    && let Some((None, Some(own))) = created.sets.get_mut(&set)
                {
                    (own.name, *made) = (name.to_owned(), Some(at));
                    return *id;
                },
                _ => {}
            }
        }
        self.push_entry(BrushHistoryEntry {
            id, at: Some(at), label, target_brush, target_set,
            kind: BrushHistoryKind::Patch { patch: Box::new(patch), deleted_bookmarks, slot_changes, before_active, fallback_active },
        });
        id
    }

    pub fn join_name_of(&mut self, target: super::LibraryRename) { self.unnamed = Some(target); }

    pub fn take_op(&mut self, redo: bool, picked: Option<(usize, DrawingPoint)>) -> Option<BrushLibraryOp> {
        let steps = if redo { &mut self.redo } else { &mut self.undo };
        let last = steps.len().checked_sub(1)?;
        let mut entry = steps.remove(picked.map_or(last, |(step, _)| step));
        entry.at = picked.map(|(_, at)| at).or(entry.at);
        self.break_coalescing();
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

    pub fn commit_step(&mut self, redo: bool, step_id: u64, current: &ToolMemory, at: DrawingPoint) -> Option<CommittedBrushStep> {
        let pos = self.in_flight.iter().position(|s| s.redo == redo && s.entry.id == step_id)?;
        let mut entry = self.in_flight.remove(pos)?.entry;
        self.last_coalesce = None;
        entry.at = entry.at.map(|_| at);
        let named = entry.at.map(|_| entry.label.clone());
        let committed = match &mut entry.kind {
            BrushHistoryKind::Values { preset, delta } => {
                self.seen.insert(*preset, current.values(*preset));
                CommittedBrushStep {
                    named,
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
                    named,
                    arrived: patch.arrivals(redo),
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
