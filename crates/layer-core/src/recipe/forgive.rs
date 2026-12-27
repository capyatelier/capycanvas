use super::read::{read_json, refused};
use super::table::PROCREATE_RECIPE_BYTES;
use super::{Engine, Mistake, Reading};
use crate::package::json::parse_json;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub(super) enum Piece {
    #[default]
    Place,
    Member(String),
    Again(String),
    RulesOn(&'static str),
    Weights,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Step<'a> { Key(&'a str), Item(usize) }
use Step::{Item, Key};

type Path<'a> = Vec<Step<'a>>;

pub fn read_saved(bytes: &[u8], name: &str) -> Reading {
    let mut json = match parse_json(bytes, PROCREATE_RECIPE_BYTES) {
        Ok(json) => json,
        Err(error) => return refused("$", error.to_string()),
    };
    loop {
        match read_json(&json, bytes.len()) {
            Reading::Mistakes(mistakes) if repair(&mut json, &mistakes, name) => {}
            reading => return reading,
        }
    }
}

fn repair(json: &mut Json, mistakes: &[Mistake], name: &str) -> bool {
    let pieces: BTreeSet<Path> = mistakes.iter().flat_map(|mistake| pieces(json, mistake)).filter_map(|path| whole(json, path)).collect();
    let mut changed = false;
    for path in pieces.iter().rev() {
        let plain = plain(json, path, name);
        let Some((last, parent)) = path.split_last() else { continue };
        let Some(parent) = parent.iter().try_fold(&mut *json, |node, step| match step { Key(key) => node.get_mut(key), Item(i) => node.get_mut(i) }) else { continue };
        changed |= match (last, parent, plain) {
            (Key(key), Json::Object(members), Some(plain)) => members.insert((*key).into(), plain.clone()) != Some(plain),
            (Key(key), Json::Object(members), None) => members.remove(*key).is_some(),
            (Item(i), Json::Array(items), _) if *i < items.len() => { items.remove(*i); true }
            _ => false,
        };
    }
    changed
}

fn pieces<'a>(json: &Json, mistake: &'a Mistake) -> Vec<Path<'a>> {
    let mut path = Path::new();
    let mut node = json;
    for segment in mistake.place.split('.').skip(1) {
        for (i, name) in segment.split(['[', ']']).filter(|name| !name.is_empty()).enumerate() {
            let item = if i > 0 { name.parse().ok() } else { node.as_array().and_then(|items| items.iter().position(|item| item["id"] == name)) };
            path.push(item.map_or(Key(name), Item));
            node = item.map_or_else(|| &node[name], |i| &node[i]);
        }
    }
    let with = |steps: &[Step<'a>]| [&path, steps].concat();
    match &mistake.piece {
        Piece::Place => vec![path],
        Piece::Member(key) => vec![with(&[Key(key)])],
        Piece::Again(id) => node.as_array().and_then(|items| items.iter().rposition(|item| item["id"] == **id)).map(|i| with(&[Item(i)])).into_iter().collect(),
        Piece::RulesOn(target) => {
            let part = &path[..2];
            let on_target = |rules: &Json, at: Path<'a>| -> Vec<Path<'a>> {
                let rules = rules.as_array().into_iter().flatten().enumerate().filter(|(_, rule)| rule["target"] == *target);
                rules.map(|(i, _)| [&at[..], &[Item(i)]].concat()).collect()
            };
            let of_part = &json["parts"][if part[1] == Item(0) { 0 } else { 1 }];
            let images = of_part["tip"]["images"].as_array().into_iter().flatten().enumerate();
            let on_images = images.flat_map(|(i, image)| on_target(&image["rules"], [part, &[Key("tip"), Key("images"), Item(i), Key("rules")]].concat()));
            on_target(&of_part["rules"], [part, &[Key("rules")]].concat()).into_iter().chain(on_images).collect()
        }
        Piece::Weights => (0..node.as_array().map_or(0, Vec::len)).map(|i| with(&[Item(i), Key("weight")])).collect(),
    }
}

fn whole<'a>(json: &Json, mut path: Path<'a>) -> Option<Path<'a>> {
    let length = match path[..] {
        [] | [Key("format" | "version")] | [Key("parts"), Item(0)] | [Key("parts"), Item(0), Key("engine"), ..] => return None,
        [Key("parts")] => {
            json["parts"].get(1)?;
            path.push(Item(1));
            2
        }
        [Key("parts"), Item(_), Key("engine" | "combine"), ..] | [Key("colors"), Key("second"), ..] | [Key("source"), Key("missing"), ..] => 2,
        [Key("parts"), _, Key("tip"), Key("images"), _, Key("rules"), _, ..] => 7,
        [Key("parts"), _, Key("tip"), Key("images"), _, Key("rules" | "weight" | "color")]
            | [Key("parts"), _, Key("texture"), Key("images"), _, Key("color")]
            | [Key("parts"), _, Key("tip"), Key("second_color"), Key("strength")] => path.len(),
        [Key("parts"), _, Key("tip"), Key("images"), _, ..] | [Key("parts"), _, Key("procreate"), Key("curves"), _, ..] => 5,
        [Key("parts"), _, Key("tip"), Key("shape" | "images")] | [Key("parts"), _, Key("texture"), ..] | [Key("source"), Key("images"), _, ..] | [Key("source"), Key("second"), Key("missing"), ..] => 3,
        [Key("parts"), _, Key("rules" | "settings" | "procreate"), _, ..] | [Key("parts"), _, Key("tip"), Key("second_color"), ..] | [Key("source"), Key("second"), Key("images"), _, ..] => 4,
        _ => path.len(),
    };
    path.truncate(length);
    Some(path)
}

fn plain(json: &Json, path: &[Step], name: &str) -> Option<Json> {
    let app = if json["parts"][0]["engine"] == Engine::Procreate.id() { "procreate" } else { "" };
    Some(match path {
        [Key("id")] => Sha256::digest(json.to_string())[..16].iter().map(|byte| format!("{byte:02x}")).collect::<String>().into(),
        [Key("name")] => name.into(),
        [Key("tool")] => "brush".into(),
        [Key("parts"), Item(0), Key("id")] => "main".into(),
        [Key("parts"), Item(_), Key("id")] => "second".into(),
        [Key("parts"), _, Key("settings")] | [Key("source"), Key("values")] | [Key("source"), Key("second"), Key("values")] => json!({}),
        [Key("parts"), _, Key("tip")] => json!({"shape": "round"}),
        [Key("source"), Key("app")] => app.into(),
        [Key("source"), Key("importer")] => "".into(),
        [Key("source")] if !app.is_empty() => json!({"app": app, "importer": "", "values": {}}),
        _ => return None,
    })
}
