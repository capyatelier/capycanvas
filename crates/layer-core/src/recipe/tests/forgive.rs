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

#[test]
fn unreadable_or_disallowed_color_falls_back_to_one_ink_without_dropping_slot() {
    let img = |n: u8| format!("{n:064x}");
    let id = "1".repeat(32);
    let slot_rule = json!({"id": "r1", "target": "size", "how": "multiply", "by": "pressure", "in": [0.0, 1.0], "out": [0.5, 1.0]});
    let base = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "ColorTip", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp", "settings": {},
            "tip": {
                "shape": "images", "order": "random",
                "images": [
                    {"id": "first", "image": img(1), "color": "bogus", "weight": 2.0, "when": {"pressure": [0.2, 0.9]}, "rules": [slot_rule]},
                    {"id": "second", "image": img(2), "color": "picture"},
                ],
            },
            "texture": {"images": [{"id": "strip", "image": img(3), "color": "second_color"}]},
        }],
    });
    let recovered = saved(&base);
    assert_eq!(recovered.main.tip.images.len(), 2);
    assert_eq!(recovered.main.tip.images[0].id, "first");
    assert_eq!(recovered.main.tip.images[0].color, None);
    assert_eq!(recovered.main.tip.images[0].weight, Some(2.0));
    assert!(!recovered.main.tip.images[0].when.is_empty());
    assert_eq!(recovered.main.tip.images[0].rules.len(), 1);
    assert_eq!(recovered.main.tip.images[1].color, Some(PictureColor::Picture));
    assert_eq!(recovered.main.texture.as_ref().unwrap().color, None);

    let v1_colored = json!({
        "format": "capy.brush", "version": 1, "id": id, "name": "V1", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp", "settings": {},
            "tip": {"shape": "images", "images": [{"id": "a", "image": img(1), "color": "picture"}]},
            "texture": {"images": [{"id": "t", "image": img(2), "color": "second_color"}]},
        }],
    });
    let v1_saved = saved(&v1_colored);
    assert_eq!(v1_saved.main.tip.images.len(), 1);
    assert_eq!(v1_saved.main.tip.images[0].color, None);
    assert_eq!(v1_saved.main.texture.as_ref().unwrap().color, None);

    let bad_slot = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "BadSlot", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp", "settings": {},
            "tip": {"shape": "images", "images": [
                {"id": "broken", "image": "not-a-hash", "color": "picture"},
                {"id": "good", "image": img(4), "color": "second_color"},
            ]},
        }],
    });
    let bad_slot_saved = saved(&bad_slot);
    assert_eq!(bad_slot_saved.main.tip.images.len(), 1);
    assert_eq!(bad_slot_saved.main.tip.images[0].id, "good");
    assert_eq!(bad_slot_saved.main.tip.images[0].color, Some(PictureColor::SecondColor));

    let all_bad = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "AllBad", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp", "settings": {},
            "tip": {"shape": "images", "images": [{"id": "broken", "image": "not-a-hash", "color": "picture"}]},
        }],
    });
    assert_eq!(saved(&all_bad).main.tip.shape, Shape::Round);

    let on_second_and_paper = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "SecondAndPaper", "tool": "brush",
        "parts": [
            {"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "round"}, "texture": {"images": [{"id": "p", "paper": "canvas", "color": "picture"}]}},
            {"id": "sec", "engine": "stamp", "combine": "multiply", "settings": {}, "tip": {"shape": "images", "images": [{"id": "s", "image": img(5), "color": "second_color"}]}},
        ],
    });
    let sec_saved = saved(&on_second_and_paper);
    assert_eq!(sec_saved.main.texture.as_ref().unwrap().color, None);
    assert_eq!(sec_saved.second.as_ref().unwrap().part.tip.images[0].color, None);
}
