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
    pair.main.texture = Some(Texture { id: "paper".into(), picture: Picture::Image(name(2)) });
    pair.second.as_mut().unwrap().part.texture = Some(Texture { id: "paper".into(), picture: Picture::Paper("document".into()) });
    let original = |n| Original { values: Map::new(), images: vec![["tip".into(), name(n)]], missing: Vec::new() };
    pair.source = Some(Source { app: "test".into(), importer: "1".into(), original: original(3), second: Some(original(4)) });
    let found = |wanted| pair.pictures().filter(|(kind, _)| *kind == wanted).map(|(_, name)| name.to_owned()).collect::<HashSet<_>>();
    assert_eq!(found(PictureUse::Tip), tips.into_iter().chain([name(1)]).collect());
    assert_eq!(found(PictureUse::Texture), HashSet::from([name(2)]));
    assert_eq!(found(PictureUse::Original), HashSet::from([name(3), name(4)]));
    let json = serde_json::from_str(&write(&pair)).unwrap();
    assert_eq!(pair.pictures().map(|(_, name)| name.to_owned()).collect::<std::collections::BTreeSet<_>>(), image_names(&json));
}
