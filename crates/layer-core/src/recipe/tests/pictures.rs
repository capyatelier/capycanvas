use super::*;
use crate::tip_masks::{BUILTIN_TIPS, builtin_picture_png, builtin_stroke_textures};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

#[test]
fn built_in_pictures_are_named_by_their_checksum() {
    let named = |asset: &str| {
        let checksum = Sha256::digest(builtin_picture_png(asset).unwrap());
        format!("{} {asset}\n", checksum.iter().map(|byte| format!("{byte:02x}")).collect::<String>())
    };
    let assets: Vec<_> = BUILTIN_TIPS.iter().copied().chain(builtin_stroke_textures()).collect();
    keep_up_to_date("assets/brushes/picture-names.txt", &assets.iter().map(|asset| named(asset)).collect::<String>());
    let names: HashSet<_> = assets.iter().map(|asset| built_in_picture_name(asset).unwrap()).collect();
    assert_eq!(names.len(), assets.len());
    assert!(assets.iter().all(|asset| built_in_picture_name(asset).and_then(built_in_picture) == Some(asset)));
}

#[test]
fn shipped_pictures_keep_their_checksum() {
    let known = |line: &&str| line.split_once(' ').is_some_and(|(name, asset)| built_in_picture(name) == Some(asset));
    let lost: Vec<_> = include_str!("fixtures/pictures-1.txt").lines().filter(|line| !known(line)).collect();
    assert!(lost.is_empty(), "saved brushes name these pictures by checksum, so CAPY_BLESS=1 is not the way out. Keep each old file under its asset name, \
        and add the changed picture under a new one. Only until the first beta with brush recipes ships may the list be written again: \
        cp assets/brushes/picture-names.txt crates/layer-core/src/recipe/tests/fixtures/pictures-1.txt\n{lost:#?}");
}

#[test]
fn a_recipe_lists_each_picture_with_its_use() {
    let mut pair = cases::opened(&cases::recipe_text("examples/pair"));
    let name = |n: u8| format!("{n:064x}");
    let tips: Vec<_> = pair.second.iter().flat_map(|second| &second.part.tip.images).chain(&pair.main.tip.images).map(|image| image.image.clone()).collect();
    pair.main.tip.second_color = Some(TipColor { image: name(1), strength: 1.0 });
    pair.main.texture = Some(Texture { id: "paper".into(), picture: Picture::Image(name(2)), color: None });
    pair.second.as_mut().unwrap().part.texture = Some(Texture { id: "paper".into(), picture: Picture::Paper("document".into()), color: None });
    let original = |n| Original { values: Map::new(), images: vec![["tip".into(), name(n)]], missing: Vec::new() };
    pair.source = Some(Source { app: "test".into(), importer: "1".into(), original: original(3), second: Some(original(4)) });
    let found = |wanted| pair.pictures().filter(|(kind, _)| *kind == wanted).map(|(_, name)| name.to_owned()).collect::<HashSet<_>>();
    assert_eq!(found(PictureUse::Tip), tips.into_iter().chain([name(1)]).collect());
    assert_eq!(found(PictureUse::Texture), HashSet::from([name(2)]));
    assert_eq!(found(PictureUse::Original), HashSet::from([name(3), name(4)]));
    let json = serde_json::from_str(&write(&pair)).unwrap();
    assert_eq!(pair.pictures().map(|(_, name)| name.to_owned()).collect::<std::collections::BTreeSet<_>>(), image_names(&json));
}

#[test]
fn colored_tip_and_texture_words_follow_v2_and_placement_rules() {
    use crate::AssetId;
    use serde_json::json;

    let img = |n: u8| format!("{n:064x}");
    let id = "0".repeat(32);
    let written_version = |recipe: &Recipe| serde_json::from_str::<Json>(&write(recipe)).unwrap()["version"].as_u64().unwrap();
    let asset = |kind: PictureUse, name: &str| {
        let own = if kind.is_tip() { crate::tip_masks::tip_asset_id(name) } else { crate::paper::paper_asset_id(name) };
        Some(AssetId::from(built_in_picture(name).unwrap_or(&own)))
    };

    let slots: Vec<_> = (0..16u8).map(|i| {
        let mut obj = json!({"id": format!("s{i}"), "image": img(i + 1)});
        match i % 4 {
            0 => { obj["color"] = json!("second_color"); }
            1 => { obj["color"] = json!("picture"); }
            2 => { obj["color"] = json!("main"); }
            _ => {}
        }
        obj
    }).collect();
    let multi = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "Sixteen", "tool": "brush",
        "colors": {"second": {"space": "srgb", "rgba": [0.9, 0.7, 0.1, 1.0]}},
        "parts": [{
            "id": "main", "engine": "stamp",
            "settings": {"secondary_color_source": "brush"},
            "tip": {"shape": "images", "order": "repeat", "images": slots},
        }],
    });
    let Reading::Recipe(recipe) = read(multi.to_string().as_bytes()) else { panic!("expected valid 16-slot colored tip") };
    assert_eq!(written_version(&recipe), 2);
    assert_eq!(read(write(&recipe).as_bytes()), Reading::Recipe(recipe.clone()));
    assert!(recipe.pictures().any(|(u, n)| u == PictureUse::ColoredTip(PictureColor::SecondColor) && n == img(1)));
    assert!(recipe.pictures().any(|(u, n)| u == PictureUse::ColoredTip(PictureColor::Picture) && n == img(2)));
    assert!(recipe.pictures().any(|(u, n)| u == PictureUse::ColoredTip(PictureColor::Main) && n == img(3)));
    assert!(recipe.pictures().any(|(u, n)| u == PictureUse::Tip && n == img(4)));

    let compiled = compile(&recipe, &asset).unwrap().brush;
    assert_eq!(compiled.tip_colors.len(), 16);
    assert_eq!(compiled.tip_color(0), Some(PictureColor::SecondColor));
    assert_eq!(compiled.tip_color(1), Some(PictureColor::Picture));
    assert_eq!(compiled.tip_color(2), Some(PictureColor::Main));
    assert_eq!(compiled.tip_color(3), None);
    assert!(compiled.tip_images.is_empty());
    assert!(compiled.active_tip_colors() && compiled.active_two_ink() && compiled.uses_second_color());
    assert!(!compiled.mixes_stamp_paint());

    let mask_copy = compiled.normalized_for_mask();
    assert!(!mask_copy.has_colored_tip() && !mask_copy.active_tip_colors());

    let plain_json = json!({
        "format": "capy.brush", "version": 1, "id": id, "name": "Plain", "tool": "brush",
        "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": img(1)}]}}],
    });
    let Reading::Recipe(plain_recipe) = read(plain_json.to_string().as_bytes()) else { panic!() };
    assert_eq!(written_version(&plain_recipe), 1);

    let ribbon_json = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "Ribbon", "tool": "brush",
        "colors": {"second": {"space": "srgb", "rgba": [0.9, 0.7, 0.1, 1.0]}},
        "parts": [{
            "id": "main", "engine": "stamp",
            "settings": {"grain_placement": "follows_stroke", "secondary_color_source": "brush"},
            "tip": {"shape": "images", "images": [{"id": "bar", "image": img(1)}]},
            "texture": {"images": [{"id": "strip", "image": img(2), "color": "second_color"}]},
        }],
    });
    let Reading::Recipe(ribbon) = read(ribbon_json.to_string().as_bytes()) else { panic!("expected valid colored ribbon") };
    assert_eq!(written_version(&ribbon), 2);
    assert!(ribbon.pictures().any(|(u, n)| u == PictureUse::ColoredTexture(PictureColor::SecondColor) && n == img(2)));
    let ribbon_brush = compile(&ribbon, &asset).unwrap().brush;
    assert_eq!(ribbon_brush.active_ribbon_color(), Some(PictureColor::SecondColor));
    assert!(ribbon_brush.active_two_ink() && ribbon_brush.uses_second_color());
    let ribbon_mask = ribbon_brush.normalized_for_mask();
    assert!(ribbon_mask.grain.as_ref().is_some_and(|g| g.texture.is_some() && g.color.is_none()));

    let mut non_ribbon = ribbon.clone();
    non_ribbon.main.settings.insert("grain_placement", table::Value::Word("moving"));
    let non_ribbon_brush = compile(&non_ribbon, &asset).unwrap().brush;
    assert_eq!(non_ribbon_brush.active_ribbon_color(), None);
    assert!(!non_ribbon_brush.active_two_ink());
    assert!(!non_ribbon_brush.uses_second_color());

    let mut mixing_tip = recipe.clone();
    mixing_tip.main.settings.insert("dilution", table::Value::Number(0.5));
    let mixing_brush = compile(&mixing_tip, &asset).unwrap().brush;
    assert!(mixing_brush.mixes_stamp_paint() && !mixing_brush.active_tip_colors() && !mixing_brush.active_two_ink());

    let mut zero_second = recipe.clone();
    zero_second.main.tip.second_color = Some(TipColor { image: img(30), strength: 0.0 });
    let zero_second_brush = compile(&zero_second, &asset).unwrap().brush;
    assert!(zero_second_brush.mixes_stamp_paint());
    assert!(!zero_second_brush.active_tip_colors() && !zero_second_brush.active_two_ink());
    assert_eq!(zero_second_brush.second_color.as_ref().map(|s| s.strength), Some(0.0));

    let v1_colored = json!({
        "format": "capy.brush", "version": 1, "id": id, "name": "V1", "tool": "brush",
        "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": img(1), "color": "picture"}]}}],
    });
    assert!(matches!(read(v1_colored.to_string().as_bytes()), Reading::Mistakes(_)));

    let v1_tex = json!({
        "format": "capy.brush", "version": 1, "id": id, "name": "V1Tex", "tool": "brush",
        "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "round"}, "texture": {"images": [{"id": "t", "image": img(2), "color": "picture"}]}}],
    });
    assert!(matches!(read(v1_tex.to_string().as_bytes()), Reading::Mistakes(_)));

    let both = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "Both", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp", "settings": {},
            "tip": {"shape": "images", "images": [{"id": "a", "image": img(1), "color": "picture"}]},
            "texture": {"images": [{"id": "t", "image": img(2), "color": "second_color"}]},
        }],
    });
    assert!(matches!(read(both.to_string().as_bytes()), Reading::Mistakes(_)));

    let on_paper = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "Paper", "tool": "brush",
        "parts": [{
            "id": "main", "engine": "stamp", "settings": {},
            "tip": {"shape": "round"},
            "texture": {"images": [{"id": "t", "paper": "canvas", "color": "picture"}]},
        }],
    });
    assert!(matches!(read(on_paper.to_string().as_bytes()), Reading::Mistakes(_)));

    let on_second_part = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "Second", "tool": "brush",
        "parts": [
            {"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "round"}},
            {"id": "sec", "engine": "stamp", "combine": "multiply", "settings": {}, "tip": {"shape": "images", "images": [{"id": "s", "image": img(1), "color": "picture"}]}},
        ],
    });
    assert!(matches!(read(on_second_part.to_string().as_bytes()), Reading::Mistakes(_)));

    let on_second_tex = json!({
        "format": "capy.brush", "version": 2, "id": id, "name": "SecondTex", "tool": "brush",
        "parts": [
            {"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "round"}},
            {"id": "sec", "engine": "stamp", "combine": "multiply", "settings": {}, "tip": {"shape": "round"}, "texture": {"images": [{"id": "t", "image": img(2), "color": "picture"}]}},
        ],
    });
    assert!(matches!(read(on_second_tex.to_string().as_bytes()), Reading::Mistakes(_)));

    for engine in ["blend", "filter"] {
        let non_stamp = json!({
            "format": "capy.brush", "version": 2, "id": id, "name": engine, "tool": "blend",
            "parts": [{"id": "main", "engine": engine, "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": img(1), "color": "picture"}]}}],
        });
        assert!(matches!(read(non_stamp.to_string().as_bytes()), Reading::Mistakes(_)), "{engine}");
    }
    for engine in ["ink", "dry_media"] {
        let non_stamp = json!({
            "format": "capy.brush", "version": 2, "id": id, "name": engine, "tool": "pen",
            "parts": [{"id": "main", "engine": engine, "settings": {}, "tip": {"shape": "round"}, "texture": {"images": [{"id": "t", "image": img(2), "color": "picture"}]}}],
        });
        assert!(matches!(read(non_stamp.to_string().as_bytes()), Reading::Mistakes(_)), "{engine}");
    }
}
