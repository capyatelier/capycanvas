use super::*;
use serde_json::json;

fn saved(json: &Json) -> Recipe {
    match read_saved(json.to_string().as_bytes(), "Kept") { Reading::Recipe(recipe) => *recipe, other => panic!("{other:?}\n{json}") }
}

fn items<'a>(node: &'a Json, list: &str) -> impl Iterator<Item = &'a Json> + use<'a> { node[list].as_array().into_iter().flatten() }

fn rules(json: &Json) -> Vec<&Json> {
    let images = items(json, "parts").flat_map(|part| items(&part["tip"], "images"));
    items(json, "parts").chain(images).flat_map(|owner| items(owner, "rules")).collect()
}

#[test]
fn a_saved_brush_opens_without_the_pieces_that_cannot_be_read() {
    let mut opened = 0;
    for case in cases::cases() {
        let text = case["recipe"].as_str().unwrap();
        let strict = read(text.as_bytes());
        if !matches!(strict, Reading::Mistakes(_)) {
            assert_eq!(read_saved(text.as_bytes(), "Kept"), strict, "{}", case["title"]);
            continue;
        }
        let before: Json = serde_json::from_str(text).unwrap();
        if before["parts"][0]["engine"] == "retouch" && !["clone", "heal", "spot_heal"].iter().any(|tool| before["tool"] == *tool) { continue; }
        let after: Json = serde_json::from_str(&write(&saved(&before))).unwrap();
        let whole = |rule: &Json| rules(&before).iter().any(|old| old["id"] == rule["id"] && old.get("when") == rule.get("when") && old.get("scale").is_some() == rule.get("scale").is_some());
        assert!(rules(&after).into_iter().all(whole), "{}\n{before}\n{after}", case["title"]);
        assert_eq!((&after["id"], &after["parts"][0]["engine"]), (&before["id"], &before["parts"][0]["engine"]), "{}", case["title"]);
        opened += 1;
    }
    assert!(opened > 50);
}

#[test]
fn a_damaged_piece_is_left_out_and_the_rest_stays() {
    let good: Json = serde_json::from_str(&cases::recipe_text("hand/dual-complete")).unwrap();
    let without = |pointer: &str| {
        let mut json = good.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        match json.pointer_mut(parent).unwrap() {
            Json::Object(members) => { members.remove(key); }
            Json::Array(items) => { items.remove(key.parse().unwrap()); }
            _ => unreachable!(),
        }
        json
    };
    let with = |pointer: &str, value: Json| {
        let mut json = good.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        json.pointer_mut(parent).unwrap()[key] = value;
        json
    };
    for (damaged, expected) in [
        (with("/parts/0/settings/flow", json!(7)), without("/parts/0/settings/flow")),
        (with("/parts/0/settings/later", json!(1)), good.clone()),
        (with("/parts/1/tip/images/1/when", json!({"later": [0, 1]})), without("/parts/1/tip/images/1")),
        (with("/parts/1/tip/images/1/when", json!({"pressure": [2, 3]})), without("/parts/1/tip/images/1")),
        (with("/parts/1/tip/images/1/image", json!("short")), without("/parts/1/tip/images/1")),
        (with("/parts/1/rules/0/when", json!({"later": [0, 1]})), without("/parts/1/rules/0")),
        (with("/parts/1/rules/0/by", json!("later")), without("/parts/1/rules/0")),
        (with("/parts/1/combine", json!("later")), without("/parts/1")),
        (with("/name", json!("")), with("/name", json!("Kept"))),
        (with("/later", json!({"a": 1})), good.clone()),
    ] {
        assert_eq!(saved(&damaged), saved(&expected), "{damaged}");
    }
    let bare = json!({"format": "capy.brush", "version": 1, "parts": [{"engine": "stamp"}]});
    let filled = saved(&bare);
    assert_eq!((&*filled.name, &*filled.main.id, filled.main.tip.shape, filled.tool), ("Kept", "main", Shape::Round, Tool::Brush));
    assert_eq!(filled.id, saved(&bare).id);
    for lost in [json!([]), json!({"format": "capy.brush", "version": 1, "parts": []}), with("/parts/0/engine", json!("later"))] {
        assert!(matches!(read_saved(lost.to_string().as_bytes(), "Kept"), Reading::Mistakes(_)), "{lost}");
    }
}
