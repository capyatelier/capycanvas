use super::{Reading, Recipe, read, write};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as Json};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(transparent)]
pub struct RecipeChange {
    steps: Vec<Step>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Step {
    Set {
        place: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<Json>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after: Option<Json>,
    },
    Order { place: Vec<String>, before: Vec<String>, after: Vec<String> },
}

impl RecipeChange {
    pub fn between(before: &Recipe, after: &Recipe) -> Self {
        let mut steps = Vec::new();
        differences(&json(before), &json(after), &mut Vec::new(), &mut steps);
        Self { steps }
    }

    pub fn is_empty(&self) -> bool { self.steps.is_empty() }

    pub fn inverted(mut self) -> Self {
        for step in &mut self.steps {
            match step {
                Step::Set { before, after, .. } => std::mem::swap(before, after),
                Step::Order { before, after, .. } => std::mem::swap(before, after),
            }
        }
        self
    }

    pub fn apply(&self, recipe: &Recipe) -> Option<Recipe> {
        let mut json = json(recipe);
        let mut orders = Vec::new();
        for step in &self.steps {
            let (Step::Set { place, .. } | Step::Order { place, .. }) = step;
            let now = place.iter().try_fold(&json, |node, key| child(node, key));
            match step {
                Step::Order { before, .. } if place == &[PARTS] => if ids(now) != *before { return None; },
                Step::Order { before, after, .. } => orders.push((place, in_order(before, after, &ids(now))?)),
                Step::Set { before, after, .. } => {
                    if now != before.as_ref() && (now != after.as_ref() || place == &[PARTS]) { return None; }
                    set(&mut json, place, after.clone())?;
                }
            }
        }
        for (place, order) in orders {
            let images = place.iter().try_fold(&mut json, |node, key| child_mut(node, key)).and_then(Json::as_array_mut);
            images.into_iter().for_each(|images| images.sort_by_key(|image| order.iter().position(|id| image["id"] == **id)));
        }
        if let Reading::Recipe(changed) = read(json.to_string().as_bytes()) { Some(*changed) } else { None }
    }
}

const PARTS: &str = "parts";
const IMAGES: &str = "images";
const RULES: &str = "rules";
const WHOLE: [&str; 5] = ["texture", "colors", "info", "extra", "source"];

fn json(recipe: &Recipe) -> Json { serde_json::from_str(&write(recipe)).expect("a written recipe is JSON") }

fn has_ids(key: &str) -> bool { matches!(key, PARTS | IMAGES | RULES) }

fn ids(items: Option<&Json>) -> Vec<String> {
    items.and_then(Json::as_array).into_iter().flatten().filter_map(|item| item["id"].as_str().map(str::to_owned)).collect()
}

fn child<'a>(node: &'a Json, key: &str) -> Option<&'a Json> {
    match node {
        Json::Array(items) => items.iter().find(|item| item["id"] == key),
        node => node.get(key),
    }
}

fn child_mut<'a>(node: &'a mut Json, key: &str) -> Option<&'a mut Json> {
    match node {
        Json::Array(items) => items.iter_mut().find(|item| item["id"] == key),
        node => node.get_mut(key),
    }
}

fn differences(before: &Json, after: &Json, place: &mut Vec<String>, steps: &mut Vec<Step>) {
    let last = place.last().cloned().unwrap_or_default();
    let in_list = has_ids(&last);
    let keys = |node: &Json| match node {
        Json::Object(members) => members.keys().cloned().collect(),
        node => ids(Some(node)),
    };
    let [old, new] = [before, after].map(keys);
    if last == PARTS || last == IMAGES && old != new { steps.push(Step::Order { place: place.clone(), before: old.clone(), after: new.clone() }); }
    for key in old.iter().chain(&new).collect::<BTreeSet<_>>() {
        let [old, new] = [before, after].map(|node| child(node, key));
        if old == new { continue; }
        place.push(key.clone());
        let opens = |side: Option<&Json>| match side {
            None => !in_list,
            Some(Json::Object(_)) => last != RULES && !WHOLE.contains(&&**key),
            Some(Json::Array(_)) => has_ids(key) && (key != PARTS || ids(old) == ids(new)),
            Some(_) => false,
        };
        if opens(old) && opens(new) {
            let empty = if old.or(new).is_some_and(Json::is_array) { Json::Array(Vec::new()) } else { Json::Object(Map::new()) };
            differences(old.unwrap_or(&empty), new.unwrap_or(&empty), place, steps);
        } else {
            steps.push(Step::Set { place: place.clone(), before: old.cloned(), after: new.cloned() });
        }
        place.pop();
    }
}

fn in_order(before: &[String], after: &[String], now: &[String]) -> Option<Vec<String>> {
    let in_all = |id: &&String| [before, after, now].iter().all(|side| side.contains(id));
    let [start, here, there] = [before, after, now].map(|order| order.iter().filter(in_all).collect::<Vec<_>>());
    if start != here && start != there && here != there { return None; }
    let [mine, theirs] = [after, now].map(|side| {
        let new = side.iter().enumerate().filter(|(_, id)| !before.contains(id));
        new.map(|(i, id)| (id, side[..i].iter().rev().find(in_all))).collect::<Vec<_>>()
    });
    if mine.iter().any(|(id, place)| theirs.iter().any(|(their_id, their_place)| id == their_id || place == their_place)) { return None; }
    let (mut order, other) = if start == here { (now.to_vec(), after) } else { (after.to_vec(), now) };
    for (i, id) in other.iter().enumerate() {
        if before.contains(id) || order.contains(id) { continue; }
        let at = other[..i].iter().rev().find_map(|earlier| order.iter().position(|id| id == earlier)).map_or(0, |at| at + 1);
        order.insert(at, id.clone());
    }
    Some(order)
}

fn set(json: &mut Json, place: &[String], value: Option<Json>) -> Option<()> {
    let [key, rest @ ..] = place else { return None };
    if rest.is_empty() {
        match (json, value) {
            (Json::Object(members), Some(value)) => { members.insert(key.clone(), value); }
            (Json::Object(members), None) => { members.remove(key); }
            (Json::Array(items), value) => match (items.iter().position(|item| item["id"] == **key), value) {
                (Some(i), Some(value)) => items[i] = value,
                (Some(i), None) => { items.remove(i); }
                (None, value) => items.extend(value),
            },
            _ => return None,
        }
        return Some(());
    }
    if let Json::Object(members) = &mut *json {
        members.entry(key.clone()).or_insert_with(|| if has_ids(key) { Json::Array(Vec::new()) } else { Json::Object(Map::new()) });
    }
    let inner = child_mut(json, key)?;
    set(inner, rest, value)?;
    let empty = inner.as_object().is_some_and(Map::is_empty) || inner.as_array().is_some_and(Vec::is_empty);
    if let Json::Object(members) = json && empty && key != "settings" { members.remove(key); }
    Some(())
}
