use super::*;
use serde_json::json;

type Edit = fn(&mut Json);

fn edited(start: &Json, edit: Edit) -> Json {
    let mut json = start.clone();
    edit(&mut json);
    json
}

fn opened(json: &Json) -> Recipe { cases::opened(&json.to_string()) }

fn joined(start: &Json, mine: &Json, theirs: &Json) -> Option<Recipe> {
    let change = RecipeChange::between(&opened(start), &opened(mine));
    let kept: RecipeChange = serde_json::from_str(&serde_json::to_string(&change).unwrap()).unwrap();
    assert_eq!(kept, change);
    change.apply(&opened(theirs))
}

fn images(json: &mut Json) -> &mut Vec<Json> { json["parts"][1]["tip"]["images"].as_array_mut().unwrap() }

fn add(json: &mut Json, part: usize, rule: Json) {
    let members = json["parts"][part].as_object_mut().unwrap();
    members.entry("rules").or_insert(json!([])).as_array_mut().unwrap().push(rule);
}

fn fades(id: &str, value: f64) -> Json { json!({"id": id, "target": "flow", "how": "multiply", "value": value}) }
fn picture(id: &str) -> Json { json!({"id": id, "image": "0".repeat(64)}) }

#[test]
fn two_windows_keep_both_changes_or_refuse_the_later_one() {
    let base: Json = serde_json::from_str(&cases::recipe_text("hand/dual-complete")).unwrap();
    let alone = edited(&base, |r| { r["parts"].as_array_mut().unwrap().pop(); });
    let in_turn = edited(&base, |r| r["parts"][1]["tip"]["order"] = json!("repeat"));
    let three = edited(&in_turn, |r| images(r).push(picture("third")));
    let cases: &[(&str, &Json, Edit, Edit, bool)] = &[
        ("a size and a rule here, a gap and a join there", &base, |r| { r["parts"][0]["settings"]["size"] = json!(90); add(r, 0, fades("soft", 0.5)); },
            |r| { r["parts"][1]["settings"]["spacing"] = json!(0.6); r["parts"][1]["combine"] = json!("overlay"); }, true),
        ("two rules of the second brush", &base, |r| add(r, 1, fades("a", 0.5)), |r| add(r, 1, fades("b", 0.5)), true),
        ("one rule under the same ID", &base, |r| add(r, 1, fades("a", 0.5)), |r| add(r, 1, fades("a", 0.2)), false),
        ("the same rule ID on each brush", &base, |r| add(r, 0, fades("a", 0.5)), |r| add(r, 1, fades("a", 0.2)), true),
        ("the main brush starts to mix", &base, |r| r["parts"][0]["settings"]["pull"] = json!(0.4), |r| r["parts"][1]["settings"]["count"] = json!(5), true),
        ("the second brush leaves, the main one changes", &base, |r| { r["parts"].as_array_mut().unwrap().pop(); }, |r| r["parts"][0]["settings"]["size"] = json!(90), false),
        ("the second brush changes, then it is gone", &base, |r| r["parts"][1]["settings"]["count"] = json!(5), |r| { r["parts"].as_array_mut().unwrap().pop(); }, false),
        ("a rule for the second brush, then it is gone", &base, |r| add(r, 1, fades("a", 0.5)), |r| { r["parts"].as_array_mut().unwrap().pop(); }, false),
        ("the second brush leaves, the name changes", &base, |r| { r["parts"].as_array_mut().unwrap().pop(); }, |r| r["name"] = json!("Other"), true),
        ("one setting on both sides", &base, |r| r["parts"][1]["settings"]["size_ratio"] = json!(2), |r| r["parts"][1]["settings"]["size_ratio"] = json!(3), false),
        ("one setting with the same value", &base, |r| r["parts"][1]["settings"]["size_ratio"] = json!(2), |r| r["parts"][1]["settings"]["size_ratio"] = json!(2), true),
        ("size ratio and size offset", &base, |r| r["parts"][1]["settings"]["size_ratio"] = json!(2), |r| r["parts"][1]["settings"]["size_offset_px"] = json!(9), true),
        ("both move the images, each in another way", &three, |r| images(r).reverse(), |r| images(r).rotate_left(1), false),
        ("two new images in two places", &in_turn, |r| images(r).insert(1, picture("here")), |r| images(r).push(picture("there")), true),
        ("two new images in one place", &in_turn, |r| images(r).push(picture("here")), |r| images(r).push(picture("there")), false),
        ("the same new image in one place", &in_turn, |r| images(r).push(picture("new")), |r| images(r).push(picture("new")), false),
        ("one new image ID in two places", &in_turn, |r| images(r).insert(1, picture("new")), |r| images(r).push(picture("new")), false),
        ("a new image where another one left", &three, |r| images(r).push(picture("here")), |r| { images(r).pop(); images(r).push(picture("there")); }, false),
        ("a new image where the images moved", &three, |r| images(r).insert(1, picture("here")), |r| images(r).reverse(), true),
        ("a rule for an image that is gone", &three, |r| images(r)[2]["rules"] = json!([fades("a", 0.5)]), |r| { images(r).pop(); }, false),
        ("a new picture for one image, another image leaves", &three, |r| images(r)[0]["image"] = json!("0".repeat(64)), |r| { images(r).pop(); }, true),
        ("info that is named like a list", &base, |r| r["info"] = json!({"images": ["a"]}), |r| r["info"] = json!({"images": ["b"]}), false),
        ("the texture leaves Contact, the texture gets tooth", &edited(&base, |r| {
            let settings = r["parts"][1]["settings"].as_object_mut().unwrap();
            settings.retain(|id, _| !id.starts_with("grain_"));
            settings.insert("grain_mode".into(), json!("contact"));
        }), |r| { r["parts"][1]["settings"].as_object_mut().unwrap().remove("grain_mode"); }, |r| r["parts"][1]["settings"]["grain_paper_tooth"] = json!(0.3), false),
    ];
    for (title, start, here, there, kept) in cases {
        let [mine, theirs] = [here, there].map(|edit| edited(start, *edit));
        let [first, second] = [joined(start, &mine, &theirs), joined(start, &theirs, &mine)];
        assert_eq!(first.is_some(), *kept, "{title}");
        assert_eq!(first, second, "{title}");
        assert_eq!(joined(start, &mine, start), Some(opened(&mine)), "{title}");
    }
    let both = [joined(&alone, &base, &base), joined(&alone, &base, &alone)];
    assert_eq!(both, [None, Some(opened(&base))]);
}

#[test]
fn a_new_order_and_a_changed_image_are_both_kept() {
    let mut start: Json = serde_json::from_str(&cases::recipe_text("hand/dual-complete")).unwrap();
    start["parts"][1]["tip"]["order"] = json!("repeat");
    let moved = edited(&start, |r| images(r).reverse());
    let pressed = edited(&start, |r| images(r)[1]["when"] = json!({"pressure": [0.4, null]}));
    let expected = edited(&moved, |r| images(r)[0]["when"] = json!({"pressure": [0.4, null]}));
    assert_eq!(joined(&start, &moved, &pressed), Some(opened(&expected)));
    assert_eq!(joined(&start, &pressed, &moved), Some(opened(&expected)));
}

#[test]
fn every_change_can_be_undone_and_done_again() {
    let recipes: Vec<_> = cases::cases().filter(|case| case["state"] == "ok").map(|case| cases::opened(case["recipe"].as_str().unwrap())).collect();
    for pair in recipes.windows(2) {
        let change = RecipeChange::between(&pair[0], &pair[1]);
        assert_eq!(change.apply(&pair[0]).as_ref(), Some(&pair[1]));
        assert_eq!(change.inverted().apply(&pair[1]).as_ref(), Some(&pair[0]));
        assert!(RecipeChange::between(&pair[0], &pair[0]).is_empty());
    }
}
