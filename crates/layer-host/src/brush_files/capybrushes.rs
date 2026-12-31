use super::{check_cancelled, manifest_refusal, BrushJobBudget, ReadBrushes};
use layer_core::authored::PortableId;
use layer_core::package::archive::{crc32, write_archive, Directory, InputMember, BRUSHES_MIMETYPE};
use layer_core::recipe::{self, built_in_picture, table::PROCREATE_RECIPE_BYTES, PictureUse, Reading, SavedRecipe};
use layer_core::tip_masks::builtin_picture_png;
use layer_ui::brush_pack::{
    manifest_version, parse_manifest_strict, BrushArchiveManifest, BrushImportRefusal, BrushPack, PackManifest,
    BRUSH_ARCHIVE_RECIPE_VERSION, MAX_BRUSH_ARCHIVE_ENTRIES, MAX_BRUSH_ARCHIVE_METADATA,
};
use layer_ui::paper_library::{
    sha256_hex, stored_paper, stored_strip_picture, stored_tip, stored_tip_picture, valid_paper_id, BrushAssetKind, BRUSH_ASSET_BYTES,
    BRUSH_ASSET_ENTRIES,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;

pub(super) const PICTURE_BYTES: usize = 32 << 20;

fn fits_use(used: PictureUse, name: &str, png: &[u8]) -> bool {
    match used {
        PictureUse::Tip => stored_tip(name, png).is_ok(),
        PictureUse::ColoredTip(color) => stored_tip_picture(name, png).is_ok_and(|picture| picture.kind.matches_color(Some(color))),
        PictureUse::Texture => stored_paper(name, png).is_ok(),
        PictureUse::ColoredTexture(color) => stored_strip_picture(name, png).is_ok_and(|picture| picture.kind.matches_color(Some(color))),
        PictureUse::Original | PictureUse::Opaque => true,
    }
}

pub fn write_capybrushes(
    output: &mut Vec<u8>, pack: &BrushPack, mut load: impl FnMut(BrushAssetKind, &str) -> Result<Vec<u8>, BrushImportRefusal>,
) -> Result<(), BrushImportRefusal> {
    let mut pack = pack.clone();
    let (mut names, mut images, mut loaded) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    for (used, name) in pack.picture_uses() {
        let kind = if used.is_texture() { BrushAssetKind::Texture } else { BrushAssetKind::Tip };
        let built_in = built_in_picture(&name);
        let png = match loaded.entry(name.clone()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(match built_in.and_then(builtin_picture_png) { Some(png) => png.into_owned(), None => load(kind, &name)? })
            }
        };
        let checksum = sha256_hex(png);
        let check_id = if built_in.is_some() { checksum.as_str() } else { name.as_str() };
        if !fits_use(used, check_id, png) { return Err(BrushImportRefusal::InvalidImage); }
        if checksum != name {
            names.insert(name, checksum.clone());
        }
        images.entry(checksum).or_insert_with(|| png.clone());
    }
    pack.rename_pictures(&names).map_err(|_| BrushImportRefusal::MemoryBudget)?;
    let mut files = vec![("mimetype".to_owned(), BRUSHES_MIMETYPE.to_vec()), ("manifest.json".to_owned(), pack.manifest().map_err(|_| BrushImportRefusal::DamagedFile)?)];
    for brush in &pack.brushes {
        files.push((format!("brushes/{}.json", brush.recipe.id().ok_or(BrushImportRefusal::DamagedFile)?), brush.recipe.text().as_bytes().to_vec()));
    }
    files.extend(images.into_iter().map(|(name, png)| (format!("images/{name}.png"), png)));
    let mut readers: Vec<_> = files.iter().map(|(_, file)| Cursor::new(file.as_slice())).collect();
    let mut members: Vec<_> = files.iter().zip(&mut readers).map(|((name, file), input)| InputMember { name, length: file.len() as u64, crc32: crc32(file), input }).collect();
    write_archive(output, &mut members, MAX_BRUSH_ARCHIVE_METADATA).map_err(|_| BrushImportRefusal::Unreadable)?;
    drop(files);
    let read = read_capybrushes(&mut Cursor::new(output), &mut BrushJobBudget::for_process(), &AtomicBool::new(false))?;
    read.skipped.first().map_or(Ok(()), |(_, why)| Err(*why))
}

pub fn read_capybrushes<R: Read + Seek>(input: &mut R, budget: &mut BrushJobBudget, cancelled: &AtomicBool) -> Result<ReadBrushes, BrushImportRefusal> {
    check_cancelled(cancelled)?;
    budget.charge_file()?;
    if input.seek(SeekFrom::End(0)).map_err(|_| BrushImportRefusal::Unreadable)? > budget.max_bytes { return Err(BrushImportRefusal::MemoryBudget); }
    let dir = Directory::read_with_mimetype(input, BRUSHES_MIMETYPE, MAX_BRUSH_ARCHIVE_ENTRIES, MAX_BRUSH_ARCHIVE_METADATA as u64)
        .map_err(|_| BrushImportRefusal::Unreadable)?;
    let member = dir.member("manifest.json").ok_or(BrushImportRefusal::DamagedFile)?;
    budget.charge_bytes(member.length)?;
    let manifest = dir.read_member(input, member, MAX_BRUSH_ARCHIVE_METADATA).map_err(|_| BrushImportRefusal::DamagedFile)?;
    let mut read = if manifest_version(&manifest).is_some_and(|version| version < BRUSH_ARCHIVE_RECIPE_VERSION) {
        read_beta(input, &dir, parse_manifest_strict(&manifest).map_err(manifest_refusal)?, budget, cancelled)?
    } else {
        read_recipes(input, &dir, PackManifest::read(&manifest).map_err(manifest_refusal)?, budget, cancelled)?
    };
    let used = read.pack.pictures();
    read.pictures.retain(|name, _| used.contains_key(name) && built_in_picture(name).is_none());
    if read.pack.brushes.is_empty() && read.pack.library.is_none() && let Some((_, why)) = read.skipped.first() { return Err(*why); }
    Ok(read)
}

fn read_recipes<R: Read + Seek>(
    input: &mut R, dir: &Directory, manifest: PackManifest, budget: &mut BrushJobBudget, cancelled: &AtomicBool,
) -> Result<ReadBrushes, BrushImportRefusal> {
    let (mut files, mut images) = (BTreeMap::new(), Vec::new());
    for member in &dir.members {
        let inside = |folder: &str, end: &str| member.name.strip_prefix(folder)?.strip_suffix(end);
        if let Some(id) = inside("brushes/", ".json").and_then(|name| name.parse::<PortableId>().ok()) {
            files.insert(id, member);
        } else if let Some(name) = inside("images/", ".png").filter(|name| valid_paper_id(name)) {
            images.push((name, member));
        } else if !["mimetype", "manifest.json"].contains(&member.name.as_str()) {
            return Err(BrushImportRefusal::DamagedFile);
        }
    }
    if manifest.listed().any(|id| !files.contains_key(&id)) { return Err(BrushImportRefusal::DamagedFile); }
    let whole: u64 = dir.members.iter().map(|member| member.length).sum();
    if !manifest.is_backup() && (images.len() > BRUSH_ASSET_ENTRIES || whole > BRUSH_ASSET_BYTES) { return Err(BrushImportRefusal::TooManyAssets); }
    budget.charge_brushes(files.len())?;
    budget.charge_bytes(files.values().map(|member| member.length).sum())?;
    budget.charge_assets(images.len(), images.iter().map(|(_, member)| member.length).sum())?;
    let mut read = ReadBrushes::default();
    for (name, member) in images {
        check_cancelled(cancelled)?;
        let png = dir.read_member(input, member, PICTURE_BYTES).map_err(|_| BrushImportRefusal::DamagedFile)?;
        if sha256_hex(&png) != name { return Err(BrushImportRefusal::DamagedFile); }
        read.pictures.insert(name.to_owned(), png);
    }
    read.skip_unknown(&manifest.skipped);
    let mut checked = BTreeMap::new();
    let mut usable = |used: PictureUse, name: &str| -> Result<(), BrushImportRefusal> {
        let png = read.pictures.get(name).ok_or(BrushImportRefusal::MissingAsset)?;
        let whole = *checked.entry((used, name.to_owned())).or_insert_with(|| fits_use(used, name, png));
        if whole { Ok(()) } else { Err(BrushImportRefusal::InvalidImage) }
    };
    let mut recipes = BTreeMap::new();
    for (id, member) in files {
        check_cancelled(cancelled)?;
        let bytes = dir.read_member(input, member, PROCREATE_RECIPE_BYTES).map_err(|_| BrushImportRefusal::DamagedFile)?;
        let (name, found) = match recipe::read(&bytes) {
            Reading::Recipe(recipe) if recipe.main.engine.stays_in_the_app() && !manifest.is_backup() => (Some(recipe.name), Err(BrushImportRefusal::DamagedFile)),
            Reading::Recipe(recipe) => {
                let found = recipe.pictures().try_for_each(|(used, name)| usable(used, name));
                (Some(recipe.name.clone()), found.and_then(|()| SavedRecipe::try_from(&*recipe).map_err(|_| BrushImportRefusal::DamagedFile)))
            }
            Reading::NeedsNewer { name, images } => {
                let found = images.iter().try_for_each(|name| usable(PictureUse::Opaque, name));
                (name, found.and_then(|()| Ok(String::from_utf8(bytes).map_err(|_| BrushImportRefusal::DamagedFile)?.into())))
            }
            Reading::Mistakes(_) => (serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|json| json["name"].as_str().map(str::to_owned)), Err(BrushImportRefusal::DamagedFile)),
        };
        let name = name.unwrap_or_else(|| member.name.clone());
        match found.and_then(|recipe| Some(recipe).filter(|recipe| recipe.id() == Some(id)).ok_or(BrushImportRefusal::DamagedFile)) {
            Ok(recipe) => { recipes.insert(id, (name, recipe)); }
            Err(why) => read.skipped.push((name, why)),
        }
    }
    read.pack = manifest.pack(recipes);
    read.pack.keep_changes_with(|used, name| usable(used, name).is_ok());
    Ok(read)
}

fn read_beta<R: Read + Seek>(
    input: &mut R, dir: &Directory, manifest: BrushArchiveManifest, budget: &mut BrushJobBudget, cancelled: &AtomicBool,
) -> Result<ReadBrushes, BrushImportRefusal> {
    budget.charge_brushes(manifest.brushes.len())?;
    let mut expected: BTreeSet<_> = ["mimetype", "manifest.json"].into();
    let mut total = 0u64;
    for asset in &manifest.assets {
        let member = dir.member(&asset.path).ok_or(BrushImportRefusal::MissingAsset)?;
        if member.compressed_length.is_some() || member.length != asset.bytes { return Err(BrushImportRefusal::DamagedFile); }
        total = total.saturating_add(asset.bytes);
        expected.insert(&asset.path);
    }
    if dir.members.len() != expected.len() { return Err(BrushImportRefusal::DamagedFile); }
    budget.charge_assets(manifest.assets.len(), total)?;
    let (mut read, mut names) = (ReadBrushes::default(), BTreeMap::new());
    for asset in &manifest.assets {
        check_cancelled(cancelled)?;
        let png = dir.read_member(input, dir.member(&asset.path).unwrap(), PICTURE_BYTES).map_err(|_| BrushImportRefusal::DamagedFile)?;
        if sha256_hex(&png) != asset.sha256 { return Err(BrushImportRefusal::DamagedFile); }
        let used = match asset.kind { BrushAssetKind::Tip => PictureUse::Tip, BrushAssetKind::Texture => PictureUse::Texture };
        if !fits_use(used, &asset.id, &png) { return Err(BrushImportRefusal::InvalidImage); }
        names.insert(asset.id.clone(), read.add_picture(png));
    }
    read.skip_unknown(&manifest.skipped);
    read.pack = manifest.into_pack().map_err(|_| BrushImportRefusal::DamagedFile)?;
    read.pack.rename_pictures(&names).map_err(|_| BrushImportRefusal::MemoryBudget)?;
    Ok(read)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush_files::classify::{classify_prefix, PrefixClass, WorkspaceFileKind};
    use crate::brush_files::tests::as_recipe;
    use layer_core::DefaultBrushPreset;
    use layer_ui::brush_library::{BrushLibraryOp, LibraryKey, SetKey};
    use layer_ui::brush_pack::{BrushExportTarget, ImportPackFilePlan, PackedBrush, PortableBrushRef, RestoreBackupMode, MAX_BRUSH_JOB_BRUSHES};
    use layer_ui::{Localizer, PenInput, SavedBrushTexture, SavedBrushTip, Tool, ToolMemory, ToolSlotMemory, UiLanguage};
    use serde_json::{json, Value as Json};

    fn read(file: &[u8]) -> Result<ReadBrushes, BrushImportRefusal> {
        read_capybrushes(&mut Cursor::new(file), &mut BrushJobBudget::for_process(), &AtomicBool::new(false))
    }

    fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut readers: Vec<_> = files.iter().map(|(_, file)| Cursor::new(file.as_slice())).collect();
        let mut members: Vec<_> = files.iter().zip(&mut readers).map(|((name, file), input)| InputMember { name, length: file.len() as u64, crc32: crc32(file), input }).collect();
        let mut out = Vec::new();
        write_archive(&mut out, &mut members, 1 << 20).unwrap();
        out
    }

    fn unzip(file: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut input = Cursor::new(file);
        let dir = Directory::read_with_mimetype(&mut input, BRUSHES_MIMETYPE, 1 << 10, 1 << 20).unwrap();
        dir.members.iter().map(|member| (member.name.clone(), dir.read_member(&mut input, member, 1 << 24).unwrap())).collect()
    }

    fn change_json(file: &mut [u8], change: impl FnOnce(&mut Json)) -> Vec<u8> {
        let mut json = serde_json::from_slice(file).unwrap();
        change(&mut json);
        serde_json::to_vec(&json).unwrap()
    }

    fn restored(pack: BrushPack) -> ToolMemory {
        let mut tools = ToolMemory::default();
        let op = BrushLibraryOp::RestoreBackup { pack: Box::new(pack), mode: RestoreBackupMode::Replace, skipped: Vec::new() };
        op.apply(&mut tools, &mut ToolSlotMemory::default(), &Localizer::shared(UiLanguage::English)).unwrap();
        tools
    }

    fn sample_tip_and_texture() -> ((String, Vec<u8>), (String, Vec<u8>)) {
        let tip_pixels = vec![205u8; 24 * 24];
        let tip_id = layer_core::tip_masks::tip_identity(24, 24, &tip_pixels);
        let tip_png = layer_core::tip_masks::encode_tip_png(24, 24, &tip_pixels).unwrap();

        let interpretation = layer_core::color::source::SourceInterpretation {
            channels: layer_core::color::source::SourceChannels::Gray,
            depth: layer_core::color::SampleDepth::U8,
            profile: Default::default(),
            profile_assumed: false,
        };
        let mut builder = layer_core::color::source::SourceBuilder::new([16, 16], interpretation, 1 << 20).unwrap();
        for y in 0..16u8 {
            builder.push_row(&[y.wrapping_mul(11); 16]).unwrap();
        }
        let mut tex_source = builder.finish().unwrap();
        tex_source.resolution = Some(layer_core::ImageResolution::ppi(300));
        let tex_id = layer_ui::paper_library::paper_identity(&tex_source).unwrap();
        let tex_png = layer_core::paper::encode_png(&tex_source).unwrap();
        ((tip_id, tip_png), (tex_id, tex_png))
    }

    #[test]
    fn capybrushes_pack_and_backup_round_trip_with_curves_tips_textures_overrides_and_tiles() {
        let loc = Localizer::shared(UiLanguage::English);
        let ((tip_id, tip_png), (tex_id, tex_png)) = sample_tip_and_texture();
        let mut tools = ToolMemory::default();
        let mut slots = ToolSlotMemory::default();
        let pb = DefaultBrushPreset::Paintbrush as u32;
        let own_id = tools.duplicate(pb, &loc).unwrap();
        BrushLibraryOp::RenameBrush { id: own_id, name: "Dry Inker".into() }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        let own_uid = tools.own_brush_uid(own_id).unwrap();
        let curve = vec![[0.0, 0.0], [0.35, 0.72], [1.0, 1.0]];
        tools.set_override(own_id, "size@pressure", 0.73, &loc).unwrap();
        tools.set_override(own_id, "flow@pressure", 0.3, &loc).unwrap();
        tools.curves.entry(own_id).or_default().insert(PenInput::Pressure.into(), layer_ui::CurveChoice::Points(curve.clone()));
        tools.tips.insert(own_id, SavedBrushTip::image(layer_core::tip_masks::tip_asset_id(&tip_id)));
        tools.textures.insert(own_id, SavedBrushTexture::image(layer_core::paper::paper_asset_id(&tex_id)));
        tools.set_override(DefaultBrushPreset::Pencil as u32, "size", 24.0, &loc).unwrap();
        let set_receipt = BrushLibraryOp::NewSet { tool: Tool::Brush, library: LibraryKey::Main, keep_tool: false, brushes: Vec::new() }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        let set_key = set_receipt.target_set.unwrap();
        let SetKey::Own(set_id) = set_key else { panic!("expected own set") };
        BrushLibraryOp::RenameSet { set: set_key, name: "Studio Inks".into() }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        let set_uid = tools.ensure_set_uid(set_id).unwrap();
        BrushLibraryOp::MoveBrushes { ids: vec![own_id], destination: set_key, index: None, family: None }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        BrushLibraryOp::ShowSetUnder { set: set_key, tool: Some(Tool::Airbrush) }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        BrushLibraryOp::SetPin { id: own_id, pinned: true }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();

        let load_png = |kind: BrushAssetKind, id: &str| -> Result<Vec<u8>, BrushImportRefusal> {
            match (kind, id) {
                (BrushAssetKind::Tip, i) if i == tip_id => Ok(tip_png.clone()),
                (BrushAssetKind::Texture, i) if i == tex_id => Ok(tex_png.clone()),
                _ => Err(BrushImportRefusal::MissingAsset),
            }
        };

        let checksums = BTreeMap::from([(tip_id.clone(), sha256_hex(&tip_png)), (tex_id.clone(), sha256_hex(&tex_png))]);
        let painted = |mut pack: BrushPack| { pack.rename_pictures(&checksums).unwrap(); as_recipe(&pack.brushes[0].painted().unwrap()) };

        let pack = tools.capture_brush_pack(&BrushExportTarget::Set { set: SetKey::Own(set_id) }, &loc).unwrap();
        let mut pack_bytes = Vec::new();
        write_capybrushes(&mut pack_bytes, &pack, load_png).unwrap();
        let decoded_pack = read(&pack_bytes).unwrap();
        assert!(decoded_pack.pack.library.is_none());
        assert_eq!((decoded_pack.pack.sets.len(), decoded_pack.pack.sets[0].name.as_str()), (1, "Studio Inks"));
        assert_eq!((decoded_pack.pack.brushes.len(), decoded_pack.pack.brushes[0].set), (1, Some(0)));
        assert_eq!(decoded_pack.pack.brushes[0].recipe.id(), Some(own_uid));
        assert_eq!(painted(decoded_pack.pack), painted(pack));
        assert_eq!(decoded_pack.pictures.into_values().collect::<BTreeSet<_>>(), [tip_png.clone(), tex_png.clone()].into());

        let mut organized = tools.clone();
        let mut apply = |op: BrushLibraryOp| op.apply(&mut organized, &mut slots, &loc).unwrap();
        apply(BrushLibraryOp::NewLibrary { sets: vec![set_key] });
        apply(BrushLibraryOp::NewLibrary { sets: Vec::new() });
        let library = layer_ui::ResolvedLibrary::of(&organized).library_of(set_key);
        for (target, makes_library, name) in [(BrushExportTarget::Library { library }, true, "New Library"), (BrushExportTarget::Set { set: set_key }, false, "Studio Inks")] {
            let mut bytes = Vec::new();
            write_capybrushes(&mut bytes, &organized.capture_brush_pack(&target, &loc).unwrap(), load_png).unwrap();
            let file = read(&bytes).unwrap().pack;
            assert_eq!((file.makes_library, file.name.as_deref(), file.sets.len(), file.brushes.len(), file.library.is_none()), (makes_library, Some(name), 1, 1, true));
            assert_eq!(file.sets[0].show_under, Some(Tool::Airbrush), "{name}");
            for word in ["palette knife", "blend"] {
                let mut files = unzip(&bytes);
                files[1].1 = change_json(&mut files[1].1, |manifest| manifest["sets"][0]["show_under"] = word.into());
                assert_eq!(read(&zip(&files)).unwrap().pack.sets[0].show_under, None, "{word}");
            }
        }
        let mut bytes = Vec::new();
        write_capybrushes(&mut bytes, &organized.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap(), load_png).unwrap();
        let saved = read(&bytes).unwrap().pack.library.unwrap();
        assert_eq!((saved.libraries.len(), saved.library_order.len(), saved.set_libraries.into_values().collect::<Vec<_>>()), (2, 3, vec![library.own().unwrap()]));

        let backup = tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
        let mut backup_bytes = Vec::new();
        write_capybrushes(&mut backup_bytes, &backup, load_png).unwrap();
        let decoded_backup = read(&backup_bytes).unwrap();
        assert!(decoded_backup.pack.sets.iter().any(|s| s.id == set_uid));
        let library = decoded_backup.pack.library.as_ref().unwrap();
        assert_eq!(library.pins, vec![PortableBrushRef::Own(own_uid)]);
        assert_eq!(library.brushes[&PortableBrushRef::Builtin(DefaultBrushPreset::Pencil)].changes.settings["size"], 24.0);
        assert_eq!(decoded_backup.pictures.len(), 2, "pictures that only an unsaved change uses");
        let again = restored(decoded_backup.pack);
        let id = again.own_brush_uids().find(|(_, uid)| *uid == own_uid).unwrap().0;
        let saved = serde_json::to_value(&again).unwrap();
        assert_eq!(saved["tips"][id.to_string()], json!({"kind": "image", "asset": layer_core::tip_masks::tip_asset_id(&checksums[&tip_id])}));
        let shown_under: Vec<_> = saved["sets"].as_object().unwrap().values().map(|set| set["show_under"].clone()).collect();
        assert_eq!(shown_under, [json!("airbrush")]);

        let mut files = unzip(&backup_bytes);
        files.retain(|(name, _)| *name != format!("images/{}.png", checksums[&tip_id]));
        let without_tip = read(&zip(&files)).unwrap();
        let kept = &without_tip.pack.library.as_ref().unwrap().brushes[&PortableBrushRef::Own(own_uid)].changes;
        assert_eq!((kept.tip.is_some(), kept.texture.is_some(), without_tip.skipped.len()), (false, true, 0));

        assert_eq!(classify_prefix(&pack_bytes, "renamed.zip"), PrefixClass::BrushArchive);
        assert_eq!(classify_prefix(&backup_bytes, "renamed.bin"), PrefixClass::BrushArchive);
    }

    fn brushes_that_come_back(release: &str, files: &[&str]) -> usize {
        let loc = Localizer::shared(UiLanguage::English);
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat").join(release);
        let library = layer_ui::EditingState::restore(&std::fs::read_to_string(folder.join("library.json")).unwrap(), &loc).tools;
        let painted = |tools: &ToolMemory| -> BTreeMap<String, layer_core::recipe::Recipe> {
            let saved = serde_json::to_value(tools).unwrap();
            let brushes = saved["brushes"].as_object().unwrap().iter();
            brushes.map(|(id, own)| (own["name"].as_str().unwrap().to_owned(), as_recipe(&tools.brush(id.parse().unwrap()).unwrap()))).collect()
        };
        let before = painted(&library);
        let mut seen = BTreeSet::new();
        for &name in files {
            let file = std::fs::read(folder.join(name).with_extension("capybrushes")).unwrap();
            let ReadBrushes { pack, pictures, skipped, .. } = read(&file).unwrap_or_else(|why| panic!("{name}: {why:?}"));
            assert_eq!(skipped, [], "{name}");
            let manifest: Json = serde_json::from_slice(&unzip(&file)[1].1).unwrap();
            let checksums: BTreeMap<_, _> = manifest["assets"].as_array().into_iter().flatten().map(|asset| ["id", "sha256"].map(|key| asset[key].as_str().unwrap().to_owned())).map(|[id, checksum]| (id, checksum)).collect();
            if checksums.is_empty() {
                let mut again = Vec::new();
                write_capybrushes(&mut again, &pack, |_, id| Ok(pictures[id].clone())).unwrap();
                let again = read(&again).unwrap();
                assert_eq!((again.pack, again.pictures), (pack.clone(), pictures), "{name}");
            } else {
                assert!(pictures.keys().collect::<BTreeSet<_>>() == checksums.values().collect(), "{name}");
            }
            let mut tools = ToolMemory::default();
            let op = if name == "backup" {
                BrushLibraryOp::RestoreBackup { pack: Box::new(pack), mode: RestoreBackupMode::Replace, skipped: Vec::new() }
            } else {
                BrushLibraryOp::ImportPack { files: vec![ImportPackFilePlan { source_name: name.into(), pack, notes: Vec::new() }], skipped: Vec::new(), library: LibraryKey::Main }
            };
            op.apply(&mut tools, &mut ToolSlotMemory::default(), &loc).unwrap();
            let after = painted(&tools);
            assert!(name != "backup" || after.keys().eq(before.keys()));
            for (brush, after) in after {
                let mut before = before[&brush].clone();
                before.rename_pictures(&checksums);
                assert_eq!(after, before, "{name}: {brush}");
                if name != "backup" { seen.insert(brush); }
            }
        }
        seen.len()
    }

    #[test]
    fn every_beta_brush_file_brings_its_brushes_back_as_they_were() {
        assert_eq!(brushes_that_come_back("1.2.0-beta", &["version-1", "version-2", "version-3", "version-4", "backup"]), 35);
        assert_eq!(brushes_that_come_back("1.2.0-beta-recipes", &["pack", "backup"]), 21);
    }

    #[test]
    fn a_backup_brings_every_brush_and_change_back_and_a_shared_set_makes_copies() {
        let loc = Localizer::shared(UiLanguage::English);
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/compat/1.2.0-beta");
        let beta = unzip(&std::fs::read(folder.join("backup.capybrushes")).unwrap());
        let manifest: Json = serde_json::from_slice(&beta[1].1).unwrap();
        let assets = manifest["assets"].as_array().unwrap().iter().map(|asset| ["id", "sha256", "path"].map(|key| asset[key].as_str().unwrap()));
        let checksums: BTreeMap<_, _> = assets.clone().map(|[id, checksum, _]| (id.to_owned(), checksum.to_owned())).collect();
        let pictures: BTreeMap<_, _> = assets.map(|[id, _, path]| (id, &beta.iter().find(|(name, _)| name == path).unwrap().1)).collect();
        let load = |_, name: &str| pictures.get(name).map(|png| png.to_vec()).ok_or(BrushImportRefusal::MissingAsset);

        let mut library: Json = serde_json::from_str(&std::fs::read_to_string(folder.join("library.json")).unwrap()).unwrap();
        let brushes = library["tools"]["brushes"].as_object_mut().unwrap();
        let (woken, twin) = brushes.iter().find(|(_, own)| own["name"] == "Woken mask").map(|(id, own)| (id.clone(), own.clone())).unwrap();
        let asset = twin["second_tip"]["asset"].as_str().unwrap();
        let other = pictures.keys().map(|id| layer_core::tip_masks::tip_asset_id(id)).find(|other| other != asset && manifest.to_string().contains(other)).unwrap();
        let mut twin = twin.clone();
        (twin["name"], twin["uid"], twin["second_tip"]["asset"]) = (json!("Twin mask"), json!(PortableId::random()), json!(other));
        let twin_id = (layer_ui::OWN_BRUSH_FIRST + 900).to_string();
        brushes.insert(twin_id.clone(), twin);
        library["tools"]["overrides"][&twin_id] = library["tools"]["overrides"][&woken].clone();
        library["tools"]["next_brush"] = json!(layer_ui::OWN_BRUSH_FIRST + 901);
        let mut tools = layer_ui::EditingState::restore(&library.to_string(), &loc).tools;
        for preset in DefaultBrushPreset::ALL { tools.duplicate(preset as u32, &loc).unwrap(); }
        for set in 1..=4 { tools.ensure_set_uid(set).unwrap(); }
        assert_ne!(as_recipe(&tools.brush(woken.parse().unwrap()).unwrap()), as_recipe(&tools.brush(twin_id.parse().unwrap()).unwrap()));

        let painted = |tools: &ToolMemory, id: u32| {
            let mut recipe = as_recipe(&tools.brush(id).unwrap());
            recipe.rename_pictures(&checksums);
            recipe.main.rules.iter_mut().for_each(|rule| rule.id.clear());
            recipe.main.rules.sort_by(|a, b| a.target.cmp(b.target));
            recipe
        };
        let name = |tools: &ToolMemory, id: u32| serde_json::to_value(tools).unwrap()["brushes"][id.to_string()]["name"].clone();
        let mut file = Vec::new();
        write_capybrushes(&mut file, &tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap(), load).unwrap();
        let ReadBrushes { pack, skipped, .. } = read(&file).unwrap();
        assert_eq!(skipped, []);
        let mut merged = tools.clone();
        let op = BrushLibraryOp::RestoreBackup { pack: Box::new(pack.clone()), mode: RestoreBackupMode::Merge, skipped: Vec::new() };
        op.apply(&mut merged, &mut ToolSlotMemory::default(), &loc).unwrap();
        for (after, how) in [(restored(pack), "in an empty library"), (merged, "right after the export")] {
            let ids: BTreeMap<_, _> = after.own_brush_uids().map(|(id, uid)| (uid, id)).collect();
            assert_eq!(ids.len(), tools.own_brush_uids().count(), "{how}");
            for (id, uid) in tools.own_brush_uids() {
                assert_eq!((name(&after, ids[&uid]), painted(&after, ids[&uid])), (name(&tools, id), painted(&tools, id)), "{how}");
            }
            for preset in DefaultBrushPreset::ALL { assert_eq!(painted(&after, preset as u32), painted(&tools, preset as u32), "{how}: {preset:?}"); }
        }

        let sets = layer_ui::ResolvedLibrary::of(&tools);
        let (mut shared, mut unshared) = (0, 0);
        for &set in sets.all_sets() {
            let title = sets.set_label(&tools, set, &loc).to_string();
            let (kept, sent): (Vec<_>, Vec<_>) = sets.brushes_of(set).iter().partition(|&&id| painted(&tools, id).main.engine.stays_in_the_app());
            unshared += kept.len();
            let pack = match tools.capture_brush_pack(&BrushExportTarget::Set { set }, &loc) {
                Err(why) => { assert!(sent.is_empty() && !kept.is_empty() && why.starts_with("Can't be shared"), "{title}: {why}"); continue }
                Ok(pack) => pack,
            };
            let mut file = Vec::new();
            write_capybrushes(&mut file, &pack, load).unwrap();
            let ReadBrushes { pack, skipped, .. } = read(&file).unwrap();
            assert_eq!(skipped, [], "{title}");
            let mut copies = ToolMemory::default();
            BrushLibraryOp::ImportPack { files: vec![ImportPackFilePlan { source_name: "set.capybrushes".into(), pack, notes: Vec::new() }], skipped: Vec::new(), library: LibraryKey::Main }
                .apply(&mut copies, &mut ToolSlotMemory::default(), &loc).unwrap();
            let after = layer_ui::ResolvedLibrary::of(&copies);
            let own: Vec<_> = after.all_sets().iter().copied().filter(|set| set.is_own()).collect();
            assert_eq!(own.len(), 1, "{title}");
            let ids = after.brushes_of(own[0]);
            assert_eq!(ids.len(), sent.len(), "{title}");
            for (&copy, &id) in ids.iter().zip(&sent) {
                assert_eq!(painted(&copies, copy), painted(&tools, id), "{title}: {id}");
                assert!(copies.own_brush_uid(copy).is_some() && copies.own_brush_uid(copy) != tools.own_brush_uid(id), "{title}: {id}");
            }
            shared += ids.len();
        }
        assert!(shared > 250 && unshared > 0, "{shared} {unshared}");
    }

    #[test]
    fn capybrushes_rejects_duplicate_uids_duplicate_keys_tampered_assets_and_classifies_other_formats() {
        let uid = PortableId::random();
        let dup_brushes = serde_json::json!({
            "format": "capy.brushes",
            "version": 1,
            "kind": "pack",
            "brushes": [
                { "uid": uid, "base": "builtin:Paintbrush", "name": "One" },
                { "uid": uid, "base": "builtin:Paintbrush", "name": "Two" }
            ]
        });
        assert_eq!(
            parse_manifest_strict(&serde_json::to_vec(&dup_brushes).unwrap()),
            Err(layer_ui::brush_pack::ManifestError::DuplicateBrushUid)
        );

        let dup_json_key = br#"{"format":"capy.brushes","version":1,"kind":"pack","name":"A","name":"B"}"#;
        assert_eq!(
            parse_manifest_strict(dup_json_key),
            Err(layer_ui::brush_pack::ManifestError::DuplicateKey)
        );

        let loc = Localizer::shared(UiLanguage::English);
        let ((tip_id, tip_png), _) = sample_tip_and_texture();
        let mut tools = ToolMemory::default();
        let mut slots = ToolSlotMemory::default();
        let own_id = tools.duplicate(DefaultBrushPreset::Paintbrush as u32, &loc).unwrap();
        BrushLibraryOp::RenameBrush { id: own_id, name: "Leaf".into() }
            .apply(&mut tools, &mut slots, &loc)
            .unwrap();
        tools.tips.insert(own_id, SavedBrushTip::image(layer_core::tip_masks::tip_asset_id(&tip_id)));
        let pack = tools.capture_brush_pack(&BrushExportTarget::Brush { id: own_id }, &loc).unwrap();
        let mut bytes = Vec::new();
        write_capybrushes(&mut bytes, &pack, |_, _| Ok(tip_png.clone())).unwrap();
        let mut tiny_budget = BrushJobBudget::for_process().with_max_bytes(16);
        assert!(read_capybrushes(&mut Cursor::new(&bytes), &mut tiny_budget, &AtomicBool::new(false)).is_err());

        let mut corrupted = bytes.clone();
        if let Some(pos) = corrupted.windows(4).rposition(|w| w == b"IDAT") {
            corrupted[pos + 4] ^= 0xff;
        }
        assert!(read_capybrushes(&mut Cursor::new(&corrupted), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).is_err());

        let sqlite = b"SQLite format 3\0xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx";
        assert_eq!(classify_prefix(sqlite, "notes.db"), PrefixClass::Other);
        assert_eq!(classify_prefix(sqlite, "fake.capybrushes"), PrefixClass::BrushArchive);
        assert!(read_capybrushes(&mut Cursor::new(sqlite), &mut BrushJobBudget::for_process(), &AtomicBool::new(false)).is_err());

        let ws_json = br#"{"format":"capycanvas-workspace","version":3,"kind":"workspace_backup"}"#;
        assert_eq!(classify_prefix(ws_json, "backup.json"), PrefixClass::WorkspacePackage(WorkspaceFileKind::WorkspaceBackup));
        let tb_json = br#"{"format":"capycanvas-workspace","version":3,"kind":"toolbar"}"#;
        assert_eq!(classify_prefix(tb_json, "bar.capytoolbar"), PrefixClass::WorkspacePackage(WorkspaceFileKind::Toolbar));

        let mut drawing_zip = Vec::new();
        let mut mime = Cursor::new(layer_core::package::archive::MIMETYPE);
        let mut mjson = Cursor::new(&b"{}"[..]);
        write_archive(
            &mut drawing_zip,
            &mut [
                InputMember {
                    name: "mimetype",
                    length: layer_core::package::archive::MIMETYPE.len() as u64,
                    crc32: crc32(layer_core::package::archive::MIMETYPE),
                    input: &mut mime,
                },
                InputMember { name: "manifest.json", length: 2, crc32: crc32(b"{}"), input: &mut mjson },
            ],
            1024,
        )
        .unwrap();
        assert_eq!(classify_prefix(&drawing_zip, "art.zip"), PrefixClass::Drawing);
        assert_eq!(classify_prefix(b"\x89PNG\r\n\x1a\nxxxx", "photo.png"), PrefixClass::Image);
    }

    #[test]
    fn a_pack_with_a_fault_is_refused_and_a_brush_with_one_is_skipped_by_name() {
        let loc = Localizer::shared(UiLanguage::English);
        let (_, (_, texture)) = sample_tip_and_texture();
        let mut tools = ToolMemory::default();
        let ids = [DefaultBrushPreset::InkSplash, DefaultBrushPreset::Paintbrush].map(|preset| tools.duplicate(preset as u32, &loc).unwrap());
        let backup = tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
        let mut written = Vec::new();
        write_capybrushes(&mut written, &BrushPack { library: None, ..backup.clone() }, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let whole = unzip(&written);
        let [first, second] = ids.map(|id| format!("brushes/{}.json", tools.own_brush_uid(id).unwrap()));
        let name = |id| backup.brushes.iter().find(|brush| brush.recipe.id() == tools.own_brush_uid(id)).unwrap().name.clone();
        let at = |files: &[(String, Vec<u8>)], path: &str| files.iter().position(|(name, _)| name == path).unwrap();
        let picture = whole.iter().position(|(name, _)| name.starts_with("images/")).unwrap();
        assert_eq!(read(&written).unwrap().pack.brushes.len(), 2);

        type Fault<'a> = &'a dyn Fn(&mut Vec<(String, Vec<u8>)>);
        let refused: [(&str, Fault); 6] = [
            ("another path", &|files| files.push(("notes.txt".into(), b"Hello".to_vec()))),
            ("a wrong checksum", &|files| files[picture].1[40] ^= 1),
            ("a library in a pack", &|files| files[1].1 = change_json(&mut files[1].1, |json| json["library"] = json!({}))),
            ("an unknown word in the manifest", &|files| files[1].1 = change_json(&mut files[1].1, |json| json["later"] = json!(1))),
            ("a broken manifest", &|files| files[1].1.truncate(20)),
            ("a listed brush that is not there", &|files| files[1].1 = change_json(&mut files[1].1, |json| json["sets"] = json!([{"id": "0".repeat(32), "name": "A", "tool": "brush", "brushes": ["1".repeat(32)]}]))),
        ];
        for (fault, make) in refused {
            let mut files = whole.clone();
            make(&mut files);
            assert_eq!(read(&zip(&files)).unwrap_err(), BrushImportRefusal::DamagedFile, "{fault}");
        }

        let (damaged, missing, invalid) = (BrushImportRefusal::DamagedFile, BrushImportRefusal::MissingAsset, BrushImportRefusal::InvalidImage);
        let skipped: [(&str, String, BrushImportRefusal, Fault); 6] = [
            ("broken text", first.clone(), damaged, &|files| files[at(&whole, &first)].1.truncate(60)),
            ("a key twice", name(ids[0]), damaged, &|files| {
                let file = &mut files[at(&whole, &first)].1;
                *file = String::from_utf8(file.clone()).unwrap().replacen('{', "{\"extra\":{},\"extra\":{},", 1).into_bytes();
            }),
            ("an unknown word", name(ids[0]), damaged, &|files| { let file = &mut files[at(&whole, &first)].1; *file = change_json(file, |json| json["parts"][0]["later"] = json!(1)); }),
            ("a brush that only the app keeps", name(ids[0]), damaged, &|files| { let file = &mut files[at(&whole, &first)].1; *file = change_json(file, |json| json["parts"] = json!([{"id": "main", "engine": "filter"}])); }),
            ("no picture", name(ids[0]), missing, &|files| { files.retain(|(name, _)| !name.starts_with("images/")); }),
            ("a texture as a tip", name(ids[0]), invalid, &|files| {
                let broken = b"\x89PNG".to_vec();
                let (old, new) = (files[picture].0[7..71].to_owned(), sha256_hex(&broken));
                files[picture] = (format!("images/{new}.png"), broken);
                let file = &mut files[at(&whole, &first)].1;
                *file = String::from_utf8(file.clone()).unwrap().replace(&old, &new).into_bytes();
            }),
        ];
        for (fault, named, why, make) in skipped {
            let mut files = whole.clone();
            make(&mut files);
            let kept = read(&zip(&files)).unwrap_or_else(|why| panic!("{fault}: {why:?}"));
            assert!(kept.skipped.contains(&(named, why)), "{fault}: {:?}", kept.skipped);
            assert!(kept.pack.brushes.iter().any(|brush| Some(brush.recipe.id().unwrap()) == tools.own_brush_uid(ids[1])), "{fault}: {second}");
        }

        let mut newer = whole.clone();
        let file = &mut newer[at(&whole, &first)].1;
        let picture = sha256_hex(&texture);
        *file = change_json(file, |json| (json["version"], json["parts"]) = (json!(9), json!([{"later": {"image": picture}}])));
        let text = String::from_utf8(file.clone()).unwrap();
        newer.push((format!("images/{picture}.png"), texture.clone()));
        let kept = read(&zip(&newer)).unwrap();
        assert_eq!(kept.skipped, []);
        assert_eq!(kept.pack.brushes.iter().filter(|brush| brush.recipe.text() == text && brush.name == name(ids[0])).count(), 1);
        assert_eq!(kept.pictures, BTreeMap::from([(picture, texture)]));
        let mut copies = ToolMemory::default();
        BrushLibraryOp::ImportPack { files: vec![ImportPackFilePlan { source_name: "later.capybrushes".into(), pack: kept.pack, notes: Vec::new() }], skipped: Vec::new(), library: LibraryKey::Main }
            .apply(&mut copies, &mut ToolSlotMemory::default(), &loc).unwrap();
        let old = tools.own_brush_uid(ids[0]).unwrap();
        let saved = serde_json::to_value(&copies).unwrap();
        let texts: Vec<_> = copies.own_brush_uids().map(|(id, new)| (new, saved["brushes"][id.to_string()]["recipe"].as_str().unwrap().to_owned())).collect();
        assert!(texts.iter().any(|(new, copied)| *new != old && *copied == text.replace(&old.to_string(), &new.to_string())), "{texts:?}");
    }

    const MINE: &str = "0123456789abcdef0123456789abcdef";

    fn padded(extra: Json) -> layer_core::recipe::Recipe {
        let text = json!({"format": "capy.brush", "version": 1, "id": MINE, "name": "Mine", "tool": "brush", "extra": extra,
            "parts": [{"id": "main", "engine": "stamp", "tip": {"shape": "round"}, "settings": {}}]}).to_string();
        let recipe = match recipe::read(text.as_bytes()) { Reading::Recipe(recipe) => recipe, other => panic!("{other:?}") };
        *recipe
    }

    fn of_size(bytes: usize) -> String {
        let text = |padding: usize| recipe::write(&padded(json!({"padding": ""}))).replace("\"padding\":\"", &format!("\"padding\":\"{}", "a".repeat(padding)));
        text(bytes - text(0).len())
    }

    fn with_mine(recipe: &str) -> (ToolMemory, u32) {
        let id = layer_ui::OWN_BRUSH_FIRST;
        let own = json!({"base": DefaultBrushPreset::Paintbrush as u32, "name": "Mine", "recipe": recipe});
        (serde_json::from_value(json!({"brushes": {id.to_string(): own}})).unwrap(), id)
    }

    fn unused(_: BrushAssetKind, _: &str) -> Result<Vec<u8>, BrushImportRefusal> { Err(BrushImportRefusal::MissingAsset) }

    #[test]
    fn a_brush_that_is_as_large_as_a_file_can_hold_never_grows() {
        let loc = Localizer::shared(UiLanguage::English);
        let (mut tools, id) = with_mine(&of_size(recipe::table::RECIPE_BYTES));
        let rename = |name: &str| BrushLibraryOp::RenameBrush { id, name: name.into() };
        let apply = |tools: &mut ToolMemory, op: BrushLibraryOp| op.apply(tools, &mut ToolSlotMemory::default(), &loc).map(|_| ());
        apply(&mut tools, rename("Nice")).unwrap();
        for target in [BrushExportTarget::Brush { id }, BrushExportTarget::LibraryBackup] {
            let mut file = Vec::new();
            write_capybrushes(&mut file, &tools.capture_brush_pack(&target, &loc).unwrap(), unused).unwrap();
            let read = read(&file).unwrap();
            assert_eq!((read.pack.brushes.len(), read.pack.brushes[0].name.as_str(), read.skipped), (1, "Nice", vec![]));
        }
        tools.set_override(id, "size@pressure", 0.73, &loc).unwrap();
        let before = serde_json::to_value(&tools).unwrap();
        let too_large = Err(BrushImportRefusal::MemoryBudget.message(&loc));
        for op in [rename("Nice again"), BrushLibraryOp::UpdateDefault { id }, BrushLibraryOp::DuplicateBrush { id, save_as_new: false }] {
            assert_eq!(apply(&mut tools, op.clone()), too_large, "{op:?}");
            assert!(serde_json::to_value(&tools).unwrap() == before, "{op:?}");
        }
        assert_eq!(tools.capture_brush_pack(&BrushExportTarget::Brush { id }, &loc).map(|_| ()), too_large);
    }

    #[test]
    fn a_brush_that_the_library_could_not_open_again_is_skipped_by_name() {
        let loc = Localizer::shared(UiLanguage::English);
        let plain = recipe::write(&padded(json!({})));
        let mut file = Vec::new();
        write_capybrushes(&mut file, &with_mine(&plain).0.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap(), unused).unwrap();
        let mut files = unzip(&file);
        files[2].1 = plain.replacen('{', &format!("{{\"extra\":{{\"numbers\":[1e14{}]}},", ",1e14".repeat(150_000)), 1).into_bytes();
        let Reading::Recipe(recipe) = recipe::read(&files[2].1) else { panic!() };
        let read = read(&zip(&files)).unwrap();
        assert_eq!((read.pack.brushes.len(), read.skipped), (0, vec![("Mine".to_owned(), BrushImportRefusal::DamagedFile)]));
        let mut imported = ReadBrushes::default();
        assert!(!imported.add_brush(&recipe));
        assert_eq!((imported.pack.brushes.len(), imported.skipped), (0, vec![("Mine".to_owned(), BrushImportRefusal::MemoryBudget)]));
    }

    #[test]
    fn a_backup_holds_a_brush_whose_recipe_the_app_cannot_read() {
        let loc = Localizer::shared(UiLanguage::English);
        let (tools, id) = with_mine(&of_size(recipe::table::RECIPE_BYTES + 1));
        let mut file = Vec::new();
        write_capybrushes(&mut file, &tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap(), unused).unwrap();
        let read = read(&file).unwrap();
        assert_eq!(read.skipped, []);
        let again = restored(read.pack);
        let (copy, uid) = again.own_brush_uids().next().unwrap();
        assert_eq!((&serde_json::to_value(&again).unwrap()["brushes"][copy.to_string()]["name"], uid.to_string().as_str()), (&json!("Mine"), MINE));
        assert_eq!(as_recipe(&again.brush(copy).unwrap()), as_recipe(&tools.brush(id).unwrap()));
        assert_eq!(serde_json::to_value(&tools).unwrap()["brushes"][id.to_string()]["recipe"].as_str().unwrap().len(), recipe::table::RECIPE_BYTES + 1);
    }

    #[test]
    fn a_pack_that_the_app_could_not_open_is_not_written() {
        let loc = Localizer::shared(UiLanguage::English);
        let (tools, _) = with_mine(&of_size(1000));
        let backup = tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
        let written = |pack: &BrushPack, png: &[u8]| write_capybrushes(&mut Vec::new(), pack, |_, _| Ok(png.to_vec()));
        assert_eq!(written(&backup, &[]), Ok(()));

        let text = backup.brushes[0].recipe.text();
        let numbered = |i: usize| PackedBrush { recipe: text.replace(MINE, &format!("{i:032x}")).into(), ..backup.brushes[0].clone() };
        let many = BrushPack { brushes: (0..=MAX_BRUSH_JOB_BRUSHES).map(numbered).collect(), ..backup.clone() };
        assert_eq!(written(&many, &[]), Err(BrushImportRefusal::TooManyBrushes));

        let with_picture = |change: &dyn Fn(&mut Json), png: &[u8]| {
            let mut json: Json = serde_json::from_str(text).unwrap();
            change(&mut json);
            let recipe = json.to_string().replace("PICTURE", &sha256_hex(png)).into();
            written(&BrushPack { brushes: vec![PackedBrush { recipe, ..backup.brushes[0].clone() }], ..backup.clone() }, png)
        };
        let tip = |json: &mut Json| json["parts"][0]["tip"] = json!({"shape": "images", "images": [{"id": "1", "image": "PICTURE"}]});
        assert_eq!(with_picture(&tip, &sample_tip_and_texture().0.1), Ok(()));
        assert_eq!(with_picture(&tip, b"no picture"), Err(BrushImportRefusal::InvalidImage));
        let original = |json: &mut Json| json["source"] = json!({"app": "clip_studio", "importer": "1", "values": {}, "images": [{"id": "1", "image": "PICTURE"}]});
        assert_eq!(with_picture(&original, &vec![0; PICTURE_BYTES + 1]), Err(BrushImportRefusal::DamagedFile));
    }

    #[test]
    fn a_backup_keeps_brushes_of_a_newer_app_and_names_the_built_ins_it_does_not_know() {
        let loc = Localizer::shared(UiLanguage::English);
        let uid = PortableId::random();
        let newer = json!({"format": "capy.brush", "version": 9, "id": uid.to_string(), "name": "Later", "tool": "brush", "parts": [{"later": 1}]}).to_string();
        let (own, pencil) = (layer_ui::OWN_BRUSH_FIRST, DefaultBrushPreset::Pencil as u32);
        let tools: ToolMemory = serde_json::from_value(json!({
            "brushes": {own.to_string(): {"base": pencil, "name": "Renamed here", "recipe": newer}, (own + 1).to_string(): {"base": pencil, "name": "Old"}},
            "overrides": {pencil.to_string(): {"size": 24.0}}, "pins": [own, pencil],
            "eraser_values": {pencil.to_string(): {"size": 77.0}},
        })).unwrap();
        let mut file = Vec::new();
        write_capybrushes(&mut file, &tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap(), |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let mut files = unzip(&file);
        files[1].1 = change_json(&mut files[1].1, |json| {
            json["library"]["pins"].as_array_mut().unwrap().insert(0, json!("builtin:FutureInkBrush"));
            json["library"]["brushes"]["builtin:FutureInkBrush"] = json!({"changes": {"settings": {"size": 3.0}}});
            json["library"]["brushes"]["builtin:Pencil"]["changes"]["later"] = json!(true);
        });
        let read_back = read(&zip(&files)).unwrap();
        assert_eq!(read_back.skipped, [("Future Ink Brush".to_owned(), BrushImportRefusal::UnsupportedVersion)]);
        let again = restored(read_back.pack);
        let id = again.own_brush_uids().find(|(_, id)| *id == uid).unwrap().0;
        let saved = serde_json::to_value(&again).unwrap();
        let own = &saved["brushes"][id.to_string()];
        assert_eq!((&own["name"], &own["recipe"]), (&json!("Renamed here"), &json!(newer)));
        assert_eq!((&saved["pins"], again.brush(pencil).unwrap().diameter), (&json!([id, pencil]), 24.0));
        assert_eq!(saved["eraser_values"], json!({pencil.to_string(): {"size": 77.0}}));

        let beta = json!({"format": "capy.brushes", "version": 4, "kind": "backup", "set_order": ["builtin:future_set", "builtin:pencil"],
            "brushes": [{"uid": PortableId::random(), "base": "builtin:FutureInkBrush", "name": "From later"}, {"uid": uid, "base": "builtin:Pencil", "name": "Mine"}],
            "members": {"builtin:pencil": ["builtin:FutureInkBrush", "builtin:Pencil", format!("uid:{uid}")]},
            "overrides": [{"target": "builtin:FutureWash", "settings": {"size": 3.0}}, {"target": "builtin:Pencil", "settings": {"size": 24.0}}],
            "pins": ["builtin:FutureWash", "builtin:Pencil"]});
        let read_back = read(&zip(&[("mimetype".into(), BRUSHES_MIMETYPE.to_vec()), ("manifest.json".into(), serde_json::to_vec(&beta).unwrap())])).unwrap();
        assert_eq!(read_back.skipped.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["From later", "Future Ink Brush", "Future Wash"]);
        let again = restored(read_back.pack);
        assert_eq!((&serde_json::to_value(&again).unwrap()["pins"], again.brush(pencil).unwrap().diameter, again.own_brush_uids().count()), (&json!([pencil]), 24.0, 1));
    }

    #[test]
    fn a_pack_with_more_than_1024_pictures_writes_and_reads_back() {
        let count = 1_050usize;
        let mut pngs = BTreeMap::new();
        let mut brushes = Vec::with_capacity(count);
        for i in 0..count {
            let mut pixels = [0u8; 64];
            pixels[0] = (i & 0xff) as u8;
            pixels[1] = (i >> 8) as u8;
            pixels[2] = 255;
            let png = layer_core::tip_masks::encode_tip_png(8, 8, &pixels).unwrap();
            let id = sha256_hex(&png);
            let uid = PortableId::random();
            let recipe: SavedRecipe = json!({
                "format": "capy.brush", "version": 1, "id": uid.to_string(), "name": format!("Tip {i}"), "tool": "brush",
                "parts": [{"id": "main", "engine": "stamp", "settings": {"size": 24.0}, "tip": {"shape": "images", "images": [{"id": "t", "image": id}]}}],
            }).to_string().into();
            pngs.insert(id, png);
            brushes.push(PackedBrush { recipe, name: format!("Tip {i}"), base: DefaultBrushPreset::Paintbrush as u32, set: Some(0), meta: Default::default() });
        }
        let pack = BrushPack {
            name: Some("Many Pictures".into()),
            sets: vec![layer_ui::brush_pack::PackedSet { id: PortableId::random(), name: "Many Pictures".into(), tool: Tool::Brush, origin: None, show_under: None }],
            brushes,
            library: None,
            makes_library: false,
        };
        let mut bytes = Vec::new();
        write_capybrushes(&mut bytes, &pack, |_, name| pngs.get(name).cloned().ok_or(BrushImportRefusal::MissingAsset)).unwrap();
        let back = read(&bytes).unwrap();
        assert_eq!(back.pack.brushes.len(), count);
        assert_eq!(back.pictures.len(), count);
        assert!(back.skipped.is_empty());
    }

    #[test]
    fn backup_uses_pack_version_6_only_when_builtin_changes_hold_v2_setting() {
        let loc = Localizer::shared(UiLanguage::English);
        let gpen = DefaultBrushPreset::GPen as u32;
        let plain: ToolMemory = serde_json::from_value(json!({"overrides": {gpen.to_string(): {"size": 32.0}}})).unwrap();
        let plain_pack = plain.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
        let plain_manifest: Json = serde_json::from_slice(&plain_pack.manifest().unwrap()).unwrap();
        assert_eq!(plain_manifest["version"], json!(5));
        let mut plain_bytes = Vec::new();
        write_capybrushes(&mut plain_bytes, &plain_pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let plain_back = read(&plain_bytes).unwrap();
        assert_eq!(restored(plain_back.pack).brush(gpen).unwrap().corner_sharpness, 0.0);

        let sharp: ToolMemory = serde_json::from_value(json!({"overrides": {gpen.to_string(): {"corner_sharpness": 0.7}}})).unwrap();
        let sharp_pack = sharp.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
        let sharp_manifest: Json = serde_json::from_slice(&sharp_pack.manifest().unwrap()).unwrap();
        assert_eq!(sharp_manifest["version"], json!(6));
        let mut sharp_bytes = Vec::new();
        write_capybrushes(&mut sharp_bytes, &sharp_pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let sharp_back = read(&sharp_bytes).unwrap();
        assert_eq!(restored(sharp_back.pack).brush(gpen).unwrap().corner_sharpness, 0.7);

        let stamp = DefaultBrushPreset::Paintbrush as u32;
        let wash: ToolMemory = serde_json::from_value(json!({"overrides": {stamp.to_string(): {"second_mode": layer_core::SecondBrushJoin::Wash as u8}}})).unwrap();
        let wash_manifest: Json = serde_json::from_slice(&wash.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap().manifest().unwrap()).unwrap();
        assert_eq!(wash_manifest["version"], json!(5));

        for join in [layer_core::SecondBrushJoin::LinearHeight, layer_core::SecondBrushJoin::LinearLight] {
            let tools: ToolMemory = serde_json::from_value(json!({"overrides": {stamp.to_string(): {"second_mode": join as u8, "size": 32.0}}})).unwrap();
            let pack = tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
            let manifest: Json = serde_json::from_slice(&pack.manifest().unwrap()).unwrap();
            assert_eq!(manifest["version"], json!(6), "{join:?}");
            let mut bytes = Vec::new();
            write_capybrushes(&mut bytes, &pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
            let back = read(&bytes).unwrap();
            assert_eq!(restored(back.pack).brush(stamp).unwrap().second_brush.unwrap().join, join, "{join:?}");
        }

        let own = layer_ui::OWN_BRUSH_FIRST;
        for (changed, version) in [(gpen, 6), (stamp, 5), (own, 6), (own + 1, 5)] {
            let hard: ToolMemory = serde_json::from_value(json!({
                "brushes": {own.to_string(): {"base": gpen, "name": "Ink"}, (own + 1).to_string(): {"base": stamp, "name": "Stamp"}},
                "overrides": {changed.to_string(): {"anti_aliasing": 0.0}},
            })).unwrap();
            let manifest: Json = serde_json::from_slice(&hard.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap().manifest().unwrap()).unwrap();
            assert_eq!(manifest["version"], json!(version), "{changed}");
        }

        let mut switched = plain_pack.clone();
        switched.library.as_mut().unwrap().brushes.get_mut(&PortableBrushRef::Builtin(DefaultBrushPreset::GPen)).unwrap()
            .changes.settings.insert("classic_second_color_mix".into(), 1.0);
        let switched_manifest: Json = serde_json::from_slice(&switched.manifest().unwrap()).unwrap();
        assert_eq!(switched_manifest["version"], json!(6));

        let unknown_mode_files: Vec<(String, Vec<u8>)> = unzip(&sharp_bytes).into_iter().map(|(name, mut data)| {
            if name == "manifest.json" {
                data = change_json(&mut data, |json| {
                    json["library"]["brushes"]["builtin:Paintbrush"] = json!({"changes": {"settings": {"second_mode": 99.0, "size": 32.0}}});
                });
            }
            (name, data)
        }).collect();
        let unknown_back = read(&zip(&unknown_mode_files)).unwrap();
        let unknown_tools = restored(unknown_back.pack);
        assert_eq!(unknown_tools.brush(stamp).unwrap().diameter, 32.0);
        assert!(unknown_tools.brush(stamp).unwrap().active_second_brush().is_none());
    }

    #[test]
    fn colored_tips_and_strips_round_trip_in_packs_and_backups_with_strict_validation() {
        use layer_core::tip_masks::{PictureKind, TipPicture, encode_strip_picture_png, encode_tip_picture_png, tip_asset_id};
        use layer_core::{GrainPlacement, PictureColor};

        let loc = Localizer::shared(UiLanguage::English);
        let ga_tip = TipPicture { kind: PictureKind::GrayAlpha, width: 8, height: 8, pixels: [90, 200].repeat(64) };
        let rgba_tip = TipPicture { kind: PictureKind::Rgba, width: 8, height: 8, pixels: [220, 40, 20, 180].repeat(64) };
        let ga_strip = TipPicture { kind: PictureKind::GrayAlpha, width: 32, height: 8, pixels: [120, 255].repeat(256) };
        let rgba_strip = TipPicture { kind: PictureKind::Rgba, width: 32, height: 8, pixels: [40, 180, 90, 255].repeat(256) };
        let gray_bar = vec![255u8; 8 * 8];

        let ga_tip_png = encode_tip_picture_png(ga_tip.kind, ga_tip.width, ga_tip.height, &ga_tip.pixels).unwrap();
        let rgba_tip_png = encode_tip_picture_png(rgba_tip.kind, rgba_tip.width, rgba_tip.height, &rgba_tip.pixels).unwrap();
        let ga_strip_png = encode_strip_picture_png(ga_strip.kind, ga_strip.width, ga_strip.height, &ga_strip.pixels).unwrap();
        let rgba_strip_png = encode_strip_picture_png(rgba_strip.kind, rgba_strip.width, rgba_strip.height, &rgba_strip.pixels).unwrap();
        let gray_bar_png = layer_core::tip_masks::encode_tip_png(8, 8, &gray_bar).unwrap();

        let (ga_tip_id, rgba_tip_id) = (ga_tip.identity(), rgba_tip.identity());
        let (ga_strip_id, rgba_strip_id) = (ga_strip.identity(), rgba_strip.identity());
        let gray_bar_id = layer_core::tip_masks::tip_identity(8, 8, &gray_bar);

        let local_pngs: BTreeMap<String, Vec<u8>> = BTreeMap::from([
            (ga_tip_id.clone(), ga_tip_png.clone()),
            (rgba_tip_id.clone(), rgba_tip_png.clone()),
            (ga_strip_id.clone(), ga_strip_png.clone()),
            (rgba_strip_id.clone(), rgba_strip_png.clone()),
            (gray_bar_id.clone(), gray_bar_png.clone()),
        ]);
        let load = |_: BrushAssetKind, id: &str| local_pngs.get(id).cloned().ok_or(BrushImportRefusal::MissingAsset);

        let mut tools = ToolMemory::default();
        let mut slots = ToolSlotMemory::default();
        let pb = DefaultBrushPreset::Paintbrush as u32;

        let tip_brush = tools.duplicate(pb, &loc).unwrap();
        BrushLibraryOp::RenameBrush { id: tip_brush, name: "Multi Color".into() }.apply(&mut tools, &mut slots, &loc).unwrap();
        tools.tips.insert(tip_brush, SavedBrushTip::Images {
            weights: Vec::new(),
            assets: vec![tip_asset_id(&ga_tip_id), tip_asset_id(&rgba_tip_id), tip_asset_id(&rgba_tip_id), tip_asset_id(&ga_tip_id)],
            order: layer_core::BrushTipOrder::Repeat,
            colors: vec![Some(PictureColor::SecondColor), Some(PictureColor::Picture), Some(PictureColor::Main), Some(PictureColor::Main)],
            slot_ids: vec![Some("two-ink".into()), Some("pic".into()), Some("pic-off".into()), Some("ink-off".into())],
        });
        BrushLibraryOp::UpdateDefault { id: tip_brush }.apply(&mut tools, &mut slots, &loc).unwrap();
        let tip_uid = tools.own_brush_uid(tip_brush).unwrap();

        let ribbon_brush = tools.duplicate(pb, &loc).unwrap();
        BrushLibraryOp::RenameBrush { id: ribbon_brush, name: "Color Ribbon".into() }.apply(&mut tools, &mut slots, &loc).unwrap();
        tools.tips.insert(ribbon_brush, SavedBrushTip::image(tip_asset_id(&gray_bar_id)));
        tools.textures.insert(ribbon_brush, SavedBrushTexture::Image { asset: layer_core::paper::paper_asset_id(&rgba_strip_id), color: Some(PictureColor::Picture) });
        tools.set_override(ribbon_brush, "grain_placement", f32::from(GrainPlacement::FollowsStroke as u8), &loc).unwrap();
        BrushLibraryOp::UpdateDefault { id: ribbon_brush }.apply(&mut tools, &mut slots, &loc).unwrap();
        let ribbon_uid = tools.own_brush_uid(ribbon_brush).unwrap();

        tools.textures.insert(pb, SavedBrushTexture::Image { asset: layer_core::paper::paper_asset_id(&ga_strip_id), color: Some(PictureColor::SecondColor) });
        tools.set_override(pb, "grain_placement", f32::from(GrainPlacement::FollowsStroke as u8), &loc).unwrap();

        let set_key = BrushLibraryOp::NewSet { tool: Tool::Brush, library: LibraryKey::Main, keep_tool: false, brushes: Vec::new() }.apply(&mut tools, &mut slots, &loc).unwrap().target_set.unwrap();
        let SetKey::Own(set_id) = set_key else { panic!() };
        tools.ensure_set_uid(set_id).unwrap();
        BrushLibraryOp::MoveBrushes { ids: vec![tip_brush, ribbon_brush], destination: set_key, index: None, family: None }.apply(&mut tools, &mut slots, &loc).unwrap();

        let pack = tools.capture_brush_pack(&BrushExportTarget::Set { set: set_key }, &loc).unwrap();
        let mut pack_bytes = Vec::new();
        write_capybrushes(&mut pack_bytes, &pack, load).unwrap();
        let pack_manifest: Json = serde_json::from_slice(&unzip(&pack_bytes)[1].1).unwrap();
        assert_eq!(pack_manifest["version"], json!(7));
        let pack_read = read(&pack_bytes).unwrap();
        assert!(pack_read.skipped.is_empty());
        assert_eq!(pack_read.pack.brushes.len(), 2);
        let tip_painted = pack_read.pack.brushes.iter().find(|b| b.recipe.id() == Some(tip_uid)).unwrap().painted().unwrap();
        assert_eq!(tip_painted.tip_colors.as_ref(), &[Some(PictureColor::SecondColor), Some(PictureColor::Picture), Some(PictureColor::Main), Some(PictureColor::Main)]);
        let ribbon_painted = pack_read.pack.brushes.iter().find(|b| b.recipe.id() == Some(ribbon_uid)).unwrap().painted().unwrap();
        assert_eq!(ribbon_painted.active_ribbon_color(), Some(PictureColor::Picture));

        let backup = tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
        let mut backup_bytes = Vec::new();
        write_capybrushes(&mut backup_bytes, &backup, load).unwrap();
        let backup_manifest: Json = serde_json::from_slice(&unzip(&backup_bytes)[1].1).unwrap();
        assert_eq!(backup_manifest["version"], json!(7));
        let backup_read = read(&backup_bytes).unwrap();
        assert!(backup_read.skipped.is_empty());

        let replaced = restored(backup_read.pack.clone());
        let mut merged = tools.clone();
        BrushLibraryOp::RestoreBackup { pack: Box::new(backup_read.pack), mode: RestoreBackupMode::Merge, skipped: Vec::new() }
            .apply(&mut merged, &mut ToolSlotMemory::default(), &loc).unwrap();
        for restored_tools in [replaced, merged] {
            assert_eq!(restored_tools.brush(pb).unwrap().active_ribbon_color(), Some(PictureColor::SecondColor));
            let rt_tip = restored_tools.own_brush_uids().find(|(_, uid)| *uid == tip_uid).unwrap().0;
            assert_eq!(restored_tools.brush(rt_tip).unwrap().tip_colors.as_ref(), tip_painted.tip_colors.as_ref());
            let rt_rib = restored_tools.own_brush_uids().find(|(_, uid)| *uid == ribbon_uid).unwrap().0;
            assert_eq!(restored_tools.brush(rt_rib).unwrap().active_ribbon_color(), Some(PictureColor::Picture));
        }

        let make_archive = |recipe: Json, png: &[u8]| -> Vec<u8> {
            let uid = recipe["id"].as_str().unwrap().to_owned();
            let sha = sha256_hex(png);
            let manifest = json!({
                "format": "capy.brushes", "version": 7, "kind": "pack",
                "sets": [{"id": PortableId::random().to_string(), "name": "S", "tool": "brush", "brushes": [uid]}],
            });
            zip(&[
                ("mimetype".into(), BRUSHES_MIMETYPE.to_vec()),
                ("manifest.json".into(), serde_json::to_vec(&manifest).unwrap()),
                (format!("brushes/{uid}.json"), serde_json::to_vec(&recipe).unwrap()),
                (format!("images/{sha}.png"), png.to_vec()),
            ])
        };

        let ga_sha = sha256_hex(&ga_tip_png);
        let rgba_sha = sha256_hex(&rgba_tip_png);
        let gray_sha = sha256_hex(&gray_bar_png);
        let big_rgba_png = encode_strip_picture_png(PictureKind::Rgba, 513, 2, &vec![200u8; 513 * 2 * 4]).unwrap();
        let big_rgba_sha = sha256_hex(&big_rgba_png);

        let invalid_cases = [
            (json!({"format": "capy.brush", "version": 1, "id": PortableId::random().to_string(), "name": "V1GA", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": ga_sha}]}}]}), ga_tip_png.as_slice()),
            (json!({"format": "capy.brush", "version": 1, "id": PortableId::random().to_string(), "name": "V1RGBA", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": rgba_sha}]}}]}), rgba_tip_png.as_slice()),
            (json!({"format": "capy.brush", "version": 2, "id": PortableId::random().to_string(), "name": "OmittedRGBA", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": rgba_sha}]}}]}), rgba_tip_png.as_slice()),
            (json!({"format": "capy.brush", "version": 2, "id": PortableId::random().to_string(), "name": "PicWithGA", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": ga_sha, "color": "picture"}]}}]}), ga_tip_png.as_slice()),
            (json!({"format": "capy.brush", "version": 2, "id": PortableId::random().to_string(), "name": "SubWithRGBA", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": rgba_sha, "color": "second_color"}]}}]}), rgba_tip_png.as_slice()),
            (json!({"format": "capy.brush", "version": 2, "id": PortableId::random().to_string(), "name": "MainWithGray", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": gray_sha, "color": "main"}]}}]}), gray_bar_png.as_slice()),
            (json!({"format": "capy.brush", "version": 2, "id": PortableId::random().to_string(), "name": "BigColorTip", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "images", "images": [{"id": "a", "image": big_rgba_sha, "color": "picture"}]}}]}), big_rgba_png.as_slice()),
            (json!({"format": "capy.brush", "version": 2, "id": PortableId::random().to_string(), "name": "OmittedStrip", "tool": "brush", "parts": [{"id": "main", "engine": "stamp", "settings": {}, "tip": {"shape": "round"}, "texture": {"images": [{"id": "t", "image": sha256_hex(&rgba_strip_png)}]}}]}), rgba_strip_png.as_slice()),
        ];
        for (bad_recipe, png) in invalid_cases {
            let name = bad_recipe["name"].as_str().unwrap().to_owned();
            assert_eq!(read(&make_archive(bad_recipe, png)).err(), Some(BrushImportRefusal::InvalidImage), "{name}");
        }

        let future_uid = PortableId::random();
        let future_recipe = json!({
            "format": "capy.brush", "version": 9, "id": future_uid.to_string(), "name": "Future", "tool": "brush",
            "parts": [{"id": "main", "engine": "future", "tip": {"image": big_rgba_sha}}],
        });
        let future_bytes = make_archive(future_recipe, &big_rgba_png);
        let future_read = read(&future_bytes).unwrap();
        assert_eq!(future_read.pack.brushes.len(), 1);
        assert_eq!(future_read.pictures.get(&big_rgba_sha), Some(&big_rgba_png));
        let mut future_again = Vec::new();
        write_capybrushes(&mut future_again, &future_read.pack, |_, id| Ok(future_read.pictures[id].clone())).unwrap();
        assert_eq!(read(&future_again).unwrap().pictures, future_read.pictures);
    }

    #[test]
    fn imported_colored_tip_survives_save_pack_v7_share_reopen_and_missing_picture() {
        use layer_core::color::{SampleDepth, source::{SourceBuilder, SourceChannels, SourceInterpretation}};
        use layer_core::tip_masks::{PictureKind, tip_asset_id};
        use layer_core::PictureColor;
        use layer_ui::{BrushPictureLibrary, BrushSettingsAction as A, HostRequestKind, TipTarget, UiAction};

        let directory = std::env::temp_dir().join(format!("capy-5c-pack7-{}", PortableId::random()));
        let mut builder = SourceBuilder::new(
            [16, 12],
            SourceInterpretation { channels: SourceChannels::Rgba, depth: SampleDepth::U8, profile: Default::default(), profile_assumed: false },
            1 << 20,
        ).unwrap();
        for y in 0..12 {
            let row: Vec<u8> = (0..16).flat_map(|x| if x < 12 && y < 10 { [235u8, 45, 25, 220] } else { [0, 0, 0, 0] }).collect();
            builder.push_row(&row).unwrap();
        }
        let source = builder.finish().unwrap();

        let (tip_id, picture, entries) = crate::papers::import_tip(&directory, &source, "Scarlet Leaf", &|| false).unwrap();
        assert_eq!(picture.kind, PictureKind::Rgba);

        let mut host = crate::NativeHost::new(layer_ui::Platform::Gtk).unwrap();
        let pb = DefaultBrushPreset::Paintbrush as u32;
        host.dispatch(UiAction::SelectBrush { id: pb }).unwrap();
        host.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
        host.dispatch(UiAction::BrushSettings { action: A::Duplicate }).unwrap();
        let own = host.session.state().brush.preset;
        host.dispatch(UiAction::BrushSettings { action: A::ImportTip { target: TipTarget::Primary } }).unwrap();
        let req = host.session.state().requests.iter().rev()
            .find_map(|r| matches!(r.kind, HostRequestKind::Paper { request: layer_ui::paper_library::PaperRequest::ImportTip }).then_some(r.id))
            .unwrap();
        let capture = host.session.capture_paper(Some(req)).unwrap();
        host.session.adopt_paper(
            &capture,
            Ok(layer_ui::paper_library::PaperResult::TipImported(tip_id.clone(), picture.kind, picture.width, picture.height, picture.pixels.clone().into(), entries.clone())),
            false,
        ).unwrap();
        assert_eq!(host.session.engine().configured_brush().tip_color(0), Some(PictureColor::Picture));

        let saved = host.session.editing_state();
        let mut reopened = crate::NativeHost::new(layer_ui::Platform::Gtk).unwrap();
        reopened.session.set_tip_library(crate::papers::list_tips(&directory).unwrap()).unwrap();
        reopened.session.restore_editing(saved.clone()).unwrap();
        reopened.dispatch(UiAction::SelectBrush { id: own }).unwrap();
        let load_req = reopened.session.state().requests.iter().rev()
            .find_map(|r| matches!(&r.kind, HostRequestKind::Paper { request: layer_ui::paper_library::PaperRequest::LoadTip { id } } if id == &tip_id).then_some(r.id))
            .unwrap();
        let task = crate::papers::PaperTask::capture(&reopened.session, Some(load_req), directory.clone()).unwrap();
        let loaded = task.work(None::<(Cursor<&[u8]>, &str)>, &AtomicBool::new(false), crate::photo_reader::local);
        task.apply(&mut reopened, loaded, false).unwrap();
        assert!(reopened.session.paint_ready());
        assert_eq!(reopened.session.engine().configured_brush().tip_color(0), Some(PictureColor::Picture));

        let loc = Localizer::shared(UiLanguage::English);
        let pack = host.session.editing_state().tools.capture_brush_pack(&BrushExportTarget::Brush { id: own }, &loc).unwrap();
        let mut bytes = Vec::new();
        write_capybrushes(&mut bytes, &pack, |kind, id| {
            assert_eq!(kind, BrushAssetKind::Tip);
            crate::papers::read_tip_png(&directory, id).map_err(|_| BrushImportRefusal::MissingAsset)
        }).unwrap();
        let decoded = read(&bytes).unwrap();
        assert_eq!(decoded.pack.brushes.len(), 1);
        let shared_dir = std::env::temp_dir().join(format!("capy-5c-shared-{}", PortableId::random()));
        crate::papers::admit_brush_assets(&shared_dir, &decoded.pictures).unwrap();

        let mut shared = crate::NativeHost::new(layer_ui::Platform::Gtk).unwrap();
        let mut shared_editing = shared.session.editing_state();
        BrushLibraryOp::ImportPack {
            files: vec![ImportPackFilePlan { source_name: "shared.capybrushes".into(), pack: decoded.pack, notes: Vec::new() }],
            skipped: Vec::new(),
            library: LibraryKey::Main,
        }.apply(&mut shared_editing.tools, &mut shared_editing.tool_slots, &loc).unwrap();
        shared.session.restore_editing(shared_editing).unwrap();
        let imported_id = shared.session.editing_state().tools.own_brush_uids().next().unwrap().0;
        shared.dispatch(UiAction::SelectBrush { id: imported_id }).unwrap();
        shared.dispatch(UiAction::BrushSettings { action: A::Open }).unwrap();
        let shared_tip_id = decoded.pictures.keys().next().unwrap().clone();
        let load_shared = shared.session.state().requests.iter().rev()
            .find_map(|r| matches!(&r.kind, HostRequestKind::Paper { request: layer_ui::paper_library::PaperRequest::LoadTip { id } } if id == &shared_tip_id).then_some(r.id))
            .unwrap();
        let task = crate::papers::PaperTask::capture(&shared.session, Some(load_shared), shared_dir.clone()).unwrap();
        let loaded = task.work(None::<(Cursor<&[u8]>, &str)>, &AtomicBool::new(false), crate::photo_reader::local);
        task.apply(&mut shared, loaded, false).unwrap();
        assert!(shared.session.paint_ready());
        assert_eq!(shared.session.engine().configured_brush().tip_color(0), Some(PictureColor::Picture));
        let shared_asset = tip_asset_id(&shared_tip_id);
        let tile = shared.session.state().brush_settings.as_ref().unwrap().pictures(BrushPictureLibrary::Tip).unwrap()
            .tiles.iter().find(|t| t.id.as_ref() == shared_asset).expect("shared recipe tip tile");
        assert!(tile.colored && tile.selected);
        assert_eq!(shared.session.tip_preview(&tile.preview_key).unwrap().len(), 64 * 64 * 4);

        let missing_dir = std::env::temp_dir().join(format!("capy-5c-missing-{}", PortableId::random()));
        let mut missing = crate::NativeHost::new(layer_ui::Platform::Gtk).unwrap();
        missing.session.restore_editing(saved).unwrap();
        missing.dispatch(UiAction::SelectBrush { id: own }).unwrap();
        let miss_req = missing.session.state().requests.iter().rev()
            .find_map(|r| matches!(&r.kind, HostRequestKind::Paper { request: layer_ui::paper_library::PaperRequest::LoadTip { id } } if id == &tip_id).then_some(r.id))
            .unwrap();
        let task = crate::papers::PaperTask::capture(&missing.session, Some(miss_req), missing_dir).unwrap();
        let miss_res = task.work(None::<(Cursor<&[u8]>, &str)>, &AtomicBool::new(false), crate::photo_reader::local);
        assert!(miss_res.is_err());
        task.apply(&mut missing, miss_res, false).unwrap();
        assert!(missing.session.tip_preview(&tip_asset_id(&tip_id)).is_none());

        std::fs::remove_dir_all(&directory).unwrap();
        std::fs::remove_dir_all(&shared_dir).unwrap();
    }

    #[test]
    fn copies_shares_and_backups_keep_classic_second_color_mix() {
        let loc = Localizer::shared(UiLanguage::English);
        let mut brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
        brush.color_dynamics.stamp_secondary_jitter = 0.15;
        brush.color_dynamics.classic_second_color_mix = true;
        let recipe = layer_core::recipe::from_snapshot(&brush, &PortableId::random().to_string(), "Grass", layer_core::recipe::Tool::Brush, &|a| a.0.to_string()).recipe;
        let own = layer_ui::OWN_BRUSH_FIRST;
        let mut tools: ToolMemory = serde_json::from_value(json!({"brushes": {own.to_string(): {
            "base": DefaultBrushPreset::Paintbrush as u32, "name": "Grass", "recipe": SavedRecipe::try_from(&recipe).unwrap().text(),
        }}})).unwrap();
        let copy = tools.duplicate(own, &loc).unwrap();
        let through_file = |target| {
            let pack = tools.capture_brush_pack(&target, &loc).unwrap();
            let mut bytes = Vec::new();
            write_capybrushes(&mut bytes, &pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
            read(&bytes).unwrap().pack
        };
        let shared = through_file(BrushExportTarget::Brush { id: copy });
        assert!(shared.brushes[0].painted().unwrap().color_dynamics.classic_second_color_mix);
        let back = restored(through_file(BrushExportTarget::LibraryBackup));
        let kept: Vec<_> = back.own_brush_uids().map(|(id, _)| back.brush(id).unwrap().color_dynamics.classic_second_color_mix).collect();
        assert_eq!(kept, [true, true]);
    }

    #[test]
    fn mix_as_one_round_trips_in_packs_and_backups_with_v2_pack_rule() {
        let loc = Localizer::shared(UiLanguage::English);
        let pb = DefaultBrushPreset::Paintbrush as u32;
        let mut brush = layer_core::default_brush(DefaultBrushPreset::Paintbrush);
        brush.wet_mix = layer_core::BrushWetMix {
            charge: 0.25,
            dilution: 0.5,
            pull: 0.6666667,
            mix_space: layer_core::ColorMixSpace::Classic,
            mix_as_one: true,
            ..Default::default()
        };
        let uid = PortableId::random();
        let recipe = layer_core::recipe::from_snapshot(&brush, &uid.to_string(), "Whole Mix", layer_core::recipe::Tool::Brush, &|a| a.0.to_string()).recipe;
        let saved = SavedRecipe::try_from(&recipe).unwrap();

        let own = layer_ui::OWN_BRUSH_FIRST;
        let tools: ToolMemory = serde_json::from_value(json!({
            "brushes": {own.to_string(): {"base": pb, "name": "Whole Mix", "recipe": saved.text()}},
        })).unwrap();

        let shared_pack = tools.capture_brush_pack(&BrushExportTarget::Brush { id: own }, &loc).unwrap();
        let mut shared_bytes = Vec::new();
        write_capybrushes(&mut shared_bytes, &shared_pack, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let shared_back = read(&shared_bytes).unwrap();
        let shared_brush = shared_back.pack.brushes[0].painted().unwrap();
        assert!(shared_brush.wet_mix.mix_as_one);
        assert_eq!((shared_brush.wet_mix.charge, shared_brush.wet_mix.dilution), (0.25, 0.5));

        let backup = tools.capture_brush_pack(&BrushExportTarget::LibraryBackup, &loc).unwrap();
        let mut backup_bytes = Vec::new();
        write_capybrushes(&mut backup_bytes, &backup, |_, _| Err(BrushImportRefusal::MissingAsset)).unwrap();
        let backup_back = read(&backup_bytes).unwrap();
        let restored_tools = restored(backup_back.pack);
        let restored_own = restored_tools.own_brush_uids().next().unwrap().0;
        assert!(restored_tools.brush(restored_own).unwrap().wet_mix.mix_as_one);

        let mut v2_backup = backup.clone();
        v2_backup.library.as_mut().unwrap().brushes.entry(PortableBrushRef::Builtin(DefaultBrushPreset::Paintbrush))
            .or_default().changes.settings.insert("mix_as_one".into(), 1.0);
        let v2_manifest: Json = serde_json::from_slice(&v2_backup.manifest().unwrap()).unwrap();
        assert_eq!(v2_manifest["version"], json!(6));
    }
}
